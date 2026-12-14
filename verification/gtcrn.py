# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "onnx==1.23.2", "onnxruntime==1.32.0"]
# ///
"""Replay and check the lossless GTCRN graph rewrite on the pinned ONNX export."""

import argparse
import hashlib
import os
import subprocess
import tempfile
from pathlib import Path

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
        assert all(
            a == b
            for i, (a, b) in enumerate(zip(shape, shapes[base], strict=True))
            if i != axis
        )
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
                    assert (
                        axis == 0
                        and helper.get_attribute_value(reader.attribute[0]) == 0
                    )
                    lo = int(data[reader.input[1]])
                    hi = lo + 1
                else:
                    assert reader.op_type == "Slice"
                    lo, hi, dim, step = [int(data[k].item()) for k in reader.input[1:]]
                    assert dim == axis and step == 1
                assert 0 <= lo < hi <= shapes[base][axis]
                assert all(
                    hi <= start or lo >= start + shapes[u][axis]
                    for start, u in offsets.items()
                )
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
                helper.make_node(
                    "Concat", ordered, [out], axis=axis, name="cache_" + node.name
                )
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

    # A single forward step returns the same state as Y [1,1,1,16]
    # and Y_h [1,1,16]. Use those directly for the cache and projection.
    def constant(key, values):
        g.initializer.append(
            numpy_helper.from_array(np.array(values, dtype=np.int64), key)
        )
        return key

    gain = constant("gain_shape", [1, 8, 1, 1])
    for i in (47, 83, 119, 287, 327, 367):
        gru = nodes[i]
        assert gru.op_type == "GRU" and shapes[gru.input[0]] == [1, 1, 8]
        assert [n.op_type for n in nodes[i + 1 : i + 4]] == [
            "Squeeze",
            "Transpose",
            "MatMul",
        ]
        assert shapes[out(i)] == shapes[out(i + 15)] == [1, 1, 1, 16]
        assert shapes[gru.output[1]] == shapes[out(i + 2)] == [1, 1, 16]
        assert (
            nodes[i + 15].input[0] == gru.output[1]
            and nodes[i + 15].op_type == "Reshape"
        )
        nodes[i + 3].input[0] = gru.output[1]
        gru.output[0] = out(i + 15)
        nodes[i + 15].Clear()
        # Sigmoid is elementwise. Move the singleton axes just once after it.
        assert nodes[i + 6].op_type == "Sigmoid" and shapes[out(i + 4)] == [1, 1, 8]
        assert shapes[out(i + 7)] == [1, 8, 1, 1]
        nodes[i + 6].input[0] = out(i + 4)
        nodes[i + 7].CopyFrom(
            helper.make_node("Reshape", [out(i + 6), gain], [out(i + 7)])
        )
        removed.update(out(i + j) for j in (1, 2, 5))

    # Three contiguous frequency slices replace per-element gathers. Leave
    # the first (129-bin) window intact to preserve ORT's MatMul fusion.
    axis = constant("freq_axis", [3])
    bounds = [(constant(f"lo{k}", [k]), constant(f"hi{k}", [k + 33])) for k in range(3)]
    windows = {}
    for i in (34, 70, 106, 271, 311, 351):
        first, second, transpose = nodes[i - 1 : i + 2]
        assert first.op_type == second.op_type == "Gather" and second.input[0] == out(
            i - 1
        )
        assert transpose.op_type == "Transpose" and nodes[i + 2].op_type == "Reshape"
        src = first.input[0]
        assert shapes[src] == [1, 8, 1, 35] and shapes[out(i + 2)] == [1, 24, 1, 33]
        assert first.attribute[0].i == 2 and second.attribute[0].i == 4
        np.testing.assert_array_equal(data[first.input[1]], [[0]])
        np.testing.assert_array_equal(
            data[second.input[1]], np.arange(33) + np.arange(3)[:, None]
        )
        assert list(transpose.attribute[0].ints) == [0, 1, 2, 4, 3, 5]
        parts = [f"window_{i}_{k}" for k in range(3)]
        windows[i] = [
            helper.make_node("Slice", [src, lo, hi, axis], [part])
            for (lo, hi), part in zip(bounds, parts, strict=True)
        ]
        second.CopyFrom(helper.make_node("Concat", parts, [out(i)], axis=2))
        nodes[i + 2].input[0] = out(i)
        removed.update([out(i - 1), out(i + 1)])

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
        slices[0][2].CopyFrom(
            helper.make_node("Split", [src], outputs, axis=dim, split=widths)
        )

    keep = []
    for i, n in enumerate(g.node):
        keep.extend(windows.get(i, ()))
        if n.output and n.output[0] not in removed:
            keep.append(n)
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
    return compact(model).SerializeToString(deterministic=True)


def compact(model):
    assert hashlib.sha256(model.SerializeToString(deterministic=True)).hexdigest() == (
        "ff9dfc55cb67247e8a5974d79280a69f35e6a2dedec7deb3f7c16e8da766042a"
    )
    g = onnx.shape_inference.infer_shapes(model).graph
    shapes = {
        v.name: [d.dim_value for d in v.type.tensor_type.shape.dim]
        for v in [*g.input, *g.value_info, *g.output]
    }
    nodes = model.graph.node
    constants = {}

    def constant(values):
        key = tuple(values)
        if key not in constants:
            constants[key] = f"layout_{len(constants)}"
            model.graph.initializer.append(
                numpy_helper.from_array(np.array(key, dtype=np.int64), constants[key])
            )
        return constants[key]

    # At each decoder step only output row 0 survives the symmetric crop.
    # For kernel row k it uses input row (2-k)*d. Keep the full cache for
    # the next step, but project only these three rows with unit dilation.
    extra = {}
    for i in (241, 271):
        n = nodes[i]
        attrs = {a.name: helper.get_attribute_value(a) for a in n.attribute}
        d = attrs["dilations"][0]
        assert n.op_type == "ConvTranspose" and attrs == {
            "group": 16,
            "kernel_shape": [3, 3],
            "strides": [1, 1],
            "pads": [2 * d, 1, 2 * d, 1],
            "dilations": [d, 1],
        }
        src = n.input[0]
        assert shapes[src] == [1, 16, 2 * d + 1, 33]
        extra[i] = helper.make_node(
            "Gather", [src, constant([0, d, 2 * d])], [f"rows_{d}"], axis=2
        )
        n.input[0] = extra[i].output[0]
        for a in n.attribute:
            if a.name == "pads":
                a.ints[:] = [2, 1, 2, 1]
            if a.name == "dilations":
                a.ints[:] = [1, 1]

    # Bidirectional GRUs return [33,2,1,4]. Concatenate both directions
    # per frequency without transposing unit dimensions.
    for i in (115, 120, 171, 176):
        src = nodes[i].output[0]
        dst = nodes[i + 3].output[0]
        assert shapes[src] == [33, 2, 1, 4] and shapes[dst] == [1, 33, 8]
        nodes[i + 3].CopyFrom(
            helper.make_node("Reshape", [src, constant(shapes[dst])], [dst])
        )

    for i in (138, 194):
        # The temporal GRUs take one step over 33 bins in parallel.
        # Y_h already contains the entire
        # output for this step, and its concatenation is the next cache.
        cache = nodes[i + 13].output[0]
        assert shapes[cache] == [1, 33, 16]
        # Keep the exact MatMul batch layout and arithmetic order.
        proj = nodes[i + 14].input[0] = f"proj_{i}"
        extra[i + 14] = helper.make_node(
            "Reshape", [cache, constant([33, 1, 16])], [proj]
        )

    needed = {v.name for v in g.output}
    live = []
    for i in reversed(range(len(nodes))):
        n = nodes[i]
        if needed.intersection(n.output):
            live.append(n)
            needed.update(n.input)
            if i in extra:
                live.append(extra[i])
                needed.update(extra[i].input)
    del nodes[:]
    nodes.extend(reversed(live))
    weights = model.graph.initializer
    keep = [v for v in weights if v.name in needed]
    del weights[:]
    weights.extend(keep)
    onnx.checker.check_model(model, full_check=True)
    return model


def verify(old, new, frames):
    options = ort.SessionOptions()
    options.intra_op_num_threads = 1
    options.inter_op_num_threads = 1
    sessions = [
        ort.InferenceSession(m, options, providers=["CPUExecutionProvider"])
        for m in (old, new)
    ]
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
        feed[inputs[0].name] = rng.standard_normal(
            inputs[0].shape, dtype=np.float32
        ) * (i % 16)
        ref, test = (s.run(None, feed) for s in sessions)
        for j, (a, b) in enumerate(zip(ref, test, strict=True)):
            np.testing.assert_array_equal(
                a.view(np.uint32), b.view(np.uint32), err_msg=f"frame {i} output {j}"
            )
        feed.update(zip((x.name for x in inputs[1:]), test[1:], strict=True))
    print(
        f"{frames} frames, {len(test)} outputs bit-identical, {len(old)} -> {len(new)} bytes"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path)
    parser.add_argument("--write", type=Path)
    parser.add_argument("--frames", type=int, default=1024)
    parser.add_argument(
        "--audio",
        nargs="+",
        type=Path,
        help="also compare native output on 16 kHz mono PCM16 WAVs",
    )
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
            subprocess.run(
                [
                    "cargo",
                    "run",
                    "--release",
                    "--locked",
                    "--manifest-path",
                    "ext/echo-native/Cargo.toml",
                    "--example",
                    "gt_real",
                    "--",
                    *paths,
                    *args.audio,
                ],
                check=True,
                env=env,
            )
    if args.write:
        args.write.write_bytes(new)
    else:
        assert new == Path(ASSET).read_bytes(), "bundled model differs"
    print("sha256", hashlib.sha256(new).hexdigest())
