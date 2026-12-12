# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "onnx==1.23.2", "onnxruntime==1.32.0"]
# ///
"""Replay and check the exact GTCRN cache rewrite on the pinned ONNX export."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np
import onnx
import onnxruntime as ort
from onnx import helper, numpy_helper

ASSET = "assets/gtcrn/gtcrn_simple.onnx"
UPSTREAM = "e77603ac0c23dac3227dd2d7135b3a585cbee2679048aecfa886657d3ae1b534"


def rewrite(model):
    g = model.graph
    data = {p.name: numpy_helper.to_array(p) for p in g.initializer}
    shapes = {
        v.name: [d.dim_value for d in v.type.tensor_type.shape.dim]
        for v in [*g.input, *g.value_info, *g.output]
    }
    # The seven chains cover static cache tensors in full. Check every target
    # coordinate against the proposed contiguous update, including reverse order.
    chains = {}
    removed = set()
    for node in g.node:
        if node.op_type != "ScatterND":
            continue
        prev, key, update = node.input
        base, offsets = chains.pop(prev, (prev, {}))
        axis = 2 if shapes[base] == [1, 16, 16, 33] else 0
        shape = shapes[update]
        assert all(a == b for i, (a, b) in enumerate(zip(shape, shapes[base], strict=True)) if i != axis)
        indices = data[key]
        rank = indices.shape[-1]
        expected = np.indices(shape[:rank]).transpose(*range(1, rank + 1), 0)
        offset = int(indices[..., axis].min())
        expected[..., axis] += offset
        np.testing.assert_array_equal(indices, expected)
        assert offset >= 0 and offset not in offsets
        offsets[offset] = update
        out = node.output[0]
        readers = [n for n in g.node if out in n.input]
        if any(n.op_type == "ScatterND" for n in readers):
            # Pre-update readers access only slices that are still untouched.
            assert out not in {v.name for v in g.output}
            for reader in readers:
                assert reader.input[0] == out
                if reader.op_type == "ScatterND":
                    continue
                if reader.op_type == "Gather":
                    assert axis == 0 and helper.get_attribute_value(reader.attribute[0]) == 0
                    lo = int(data[reader.input[1]])
                    hi = lo + 1
                else:
                    assert reader.op_type == "Slice"
                    lo, hi, dim, step = [int(data[k].item()) for k in reader.input[1:]]
                    assert dim == axis and step == 1
                assert 0 <= lo < hi <= shapes[base][axis]
                assert all(hi <= start or lo >= start + shapes[u][axis] for start, u in offsets.items())
                reader.input[0] = base
            chains[out] = (base, offsets)
            removed.add(out)
        else:
            ordered = []
            pos = 0
            for start, u in sorted(offsets.items()):
                assert start == pos
                ordered.append(u)
                pos += shapes[u][axis]
            assert pos == shapes[base][axis]
            node.CopyFrom(
                helper.make_node("Concat", ordered, [out], axis=axis, name="cache_" + node.name)
            )
    assert not chains and len(removed) == 11

    # Operations with static memory layout in this pinned export.
    nodes = g.node

    def out(i):
        return nodes[i].output[0]

    for i in (58, 94, 130, 298, 338, 378):
        # [1,8,1,33] -> [1,8,2,33] interleaves channels directly.
        inputs = [nodes[j].input[0] for j in (i - 2, i - 1)]
        assert all(shapes[x] == [1, 8, 1, 33] for x in inputs)
        assert nodes[i + 1].op_type == "Transpose" and helper.get_attribute_value(
            nodes[i + 1].attribute[0]
        ) == [0, 2, 1, 3, 4]
        assert nodes[i + 2].op_type == "Reshape"
        nodes[i + 1].CopyFrom(helper.make_node("Concat", inputs, [out(i + 1)], axis=2))
        removed.update(out(j) for j in (i - 2, i - 1, i))
    # Real and imaginary inputs already have these shapes earlier in the graph.
    assert shapes[out(1)] == shapes[out(401)] == shapes[out(3)] == shapes[out(404)]
    for n in nodes[403:]:
        for k, x in enumerate(n.input):
            n.input[k] = {out(401): out(1), out(404): out(3)}.get(x, x)
    removed.update(out(j) for j in (400, 401, 404))
    # The analysis and synthesis matrices are exact transposes.
    x, y = [nodes[i].input[1] for i in (15, 398)]
    np.testing.assert_array_equal(data[x].T.view(np.uint32), data[y].view(np.uint32))
    nodes[398].input[1] = "synthesis"
    nodes.insert(398, helper.make_node("Transpose", [x], ["synthesis"], perm=[1, 0]))

    # All these splits have constant boundaries and disjoint, exhaustive slices.
    groups = {}
    for n in g.node:
        if n.op_type == "Slice" and n.output[0] not in removed:
            src = n.input[0]
            lo, hi, dim, *step = [int(data[k].item()) for k in n.input[1:]]
            assert not step or step == [1]
            groups.setdefault((src, dim), []).append((lo, hi, n))
    for (src, dim), slices in groups.items():
        if len(slices) < 2:
            continue
        size = shapes[src][dim]
        widths, outputs = [], []
        for lo, hi, n in sorted(slices):
            assert lo == sum(widths)
            widths.append(min(size, hi) - lo)
            outputs.append(n.output[0])
        assert sum(widths) == size
        for _, _, n in slices[1:]:
            n.Clear()
        slices[0][2].CopyFrom(helper.make_node("Split", [src], outputs, axis=dim, split=widths))

    keep = [n for n in g.node if n.output and n.output[0] not in removed]
    used = {k for n in keep for k in n.input}
    for field, items in [
        (g.node, keep),
        (g.initializer, [v for v in g.initializer if v.name in used]),
        (g.value_info, []),
    ]:
        del field[:]
        field.extend(items)
    assert not any(n.op_type == "ScatterND" for n in g.node)
    onnx.checker.check_model(model, full_check=True)
    return model.SerializeToString(deterministic=True)


def verify(old, new, frames):
    options = ort.SessionOptions()
    options.intra_op_num_threads = 1
    options.inter_op_num_threads = 1
    sessions = [ort.InferenceSession(m, options, providers=["CPUExecutionProvider"]) for m in (old, new)]
    inputs = sessions[0].get_inputs()
    rng = np.random.default_rng(886)
    for i in range(frames):
        if i % 128 == 0:
            feed = {
                x.name: (
                    rng.standard_normal(x.shape, dtype=np.float32)
                    if i % 256
                    else np.zeros(x.shape, dtype=np.float32)
                )
                for x in inputs
            }
        feed[inputs[0].name] = rng.standard_normal(inputs[0].shape, dtype=np.float32) * (i % 16)
        ref, test = (s.run(None, feed) for s in sessions)
        for j, (a, b) in enumerate(zip(ref, test, strict=True)):
            np.testing.assert_array_equal(
                a.view(np.uint32), b.view(np.uint32), err_msg=f"frame {i} output {j}"
            )
        feed.update(zip((x.name for x in inputs[1:]), test[1:], strict=True))
    print(f"{frames} frames, {len(test)} outputs bit-identical, {len(old)} -> {len(new)} bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path)
    parser.add_argument("--write", type=Path)
    parser.add_argument("--frames", type=int, default=1024)
    parser.add_argument("--audio", nargs="+", type=Path, help="also compare native output on 16 kHz mono PCM16 WAVs")
    args = parser.parse_args()
    if not __debug__ or args.frames < 1:
        parser.error("enable assertions and choose a positive frame count")
    old = (
        args.input.read_bytes()
        if args.input
        else subprocess.check_output(["git", "show", "241fc96:" + ASSET])
    )
    assert hashlib.sha256(old).hexdigest() == UPSTREAM
    new = rewrite(onnx.load_from_string(old))
    verify(old, new, args.frames)
    if args.audio:
        with tempfile.TemporaryDirectory(prefix="echo-gtcrn-") as tmp:
            paths = [Path(tmp, name + ".onnx") for name in ("upstream", "rewritten")]
            for path, data in zip(paths, (old, new), strict=True):
                path.write_bytes(data)
            env = os.environ.copy()
            libraries = list(Path("third_party/sherpa-onnx").glob("*/lib"))
            if len(libraries) == 1:
                env.setdefault("SHERPA_ONNX_LIB_DIR", str(libraries[0].resolve()))
            subprocess.run(["cargo", "run", "--release", "--locked", "--manifest-path",
                            "ext/echo-native/Cargo.toml", "--example", "gt_real", "--",
                            *paths, *args.audio], check=True, env=env)
    if args.write:
        args.write.write_bytes(new)
    else:
        assert new == Path(ASSET).read_bytes(), "bundled model differs"
    print("sha256", hashlib.sha256(new).hexdigest())
