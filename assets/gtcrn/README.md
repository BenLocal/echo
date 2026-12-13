# GTCRN streaming model

Echo ships a lossless graph rewrite of [gtcrn_simple.onnx from sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx). The [original GTCRN implementation and model](https://github.com/Xiaobin-Rong/gtcrn) are by Rong Xiaobin. The MIT notice is in [LICENSE](LICENSE).

| File | Bytes | SHA-256 |
|---|---:|---|
| Upstream | 535638 | `e77603ac0c23dac3227dd2d7135b3a585cbee2679048aecfa886657d3ae1b534` |
| Bundled | 189216 | `ff9dfc55cb67247e8a5974d79280a69f35e6a2dedec7deb3f7c16e8da766042a` |

The [rewrite script](../../verification/gtcrn.py) checks the static index maps, replaces cache updates with contiguous copies and reuses existing weights. It also builds six frequency windows from contiguous slices and reuses the outputs of six single-step GRUs. It preserves the streaming interface and floating-point precision. To regenerate the graph in memory, compare all four outputs bit for bit on the CPU and verify the bundled file, run this from the repository root.

```sh
uv run verification/gtcrn.py --frames 10000
```

With the native Rust build dependencies available, add `--audio /path/to/test_wavs/*.wav` to run the [Sherpa ONNX comparison](../../ext/echo-native/examples/gt_real.rs) on 16 kHz mono PCM16 files. It checks every output block and the flushed tail for three input block sizes, including a reset between streams.

By default the original comes from commit `241fc96`. For a shallow checkout, supply the downloaded upstream file with `--input /path/to/gtcrn_simple.onnx`. Use `--write /path/to/output.onnx` to save a verified copy. The output comparison covers the selected frames and runtime. Other inference backends may produce different rounding.
