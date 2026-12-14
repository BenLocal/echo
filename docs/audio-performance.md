# Linux 音频回放验证

基线为 16c0aa0，两版使用相同的 audio_replay 示例、锁定依赖和 Release 配置。以下数据采集于第一轮优化后。随后混音器改为直接读取降噪队列，并推迟为不足一帧的输入分配输出缓冲区。更新后的示例需要新版音频模块，30 秒全效果回放的 PCM 哈希与基线一致，未重跑全部计时。i5-1340P，Rust 1.99，固定逻辑核 2，每组预热 10 秒，交替顺序各跑 8 轮。[80 次原始结果](audio-benchmark.csv)

`cargo run --release --locked --manifest-path ext/echo-native/Cargo.toml --example audio_replay -- 30 full FLAC` 测量 30 秒合成双路输入。模式依次为 plain、agc、aec、full，逐级增加自动增益、回声消除和降噪。CPU 毫秒覆盖整个进程，elapsed_us 包含处理、校验和封口，帧分位数按 10 毫秒输入计，不含设备、队列和识别。各组处理前后输出哈希一致。

普通 WAV 每帧 P95 中位数从 3.69 降至 2.61 微秒。全效果 FLAC 进程 CPU 中位数从 2327 降至 2232 毫秒，变化落在波动内。仅开启自动增益和回声消除时从 272 增至 284 毫秒，同样无法判定。主要开销仍为 GTCRN 推理。
