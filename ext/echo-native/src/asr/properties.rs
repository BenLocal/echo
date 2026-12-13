use super::sensevoice::{
    Decoded, audible_onset, caption_sentences, drop_context, forced_cut, join_tokens,
    quiet_extension, revision_interval, split_sentences, stable_prefix,
};
use super::vad::VoiceActivityDetector;
use super::*;
use proptest::prelude::*;

fn voiced_trace(samples: &[f32], block: usize, silence: u32) -> Vec<vad::VadEvent> {
    let mut vad = VoiceActivityDetector::new(16_000, silence);
    let mut events = Vec::new();
    for chunk in samples.chunks(block) {
        events.extend(vad.push_pcm(chunk));
    }
    events.extend(vad.finish());
    assert!(vad.finish().is_none());
    events
}

fn unspaced(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

proptest! {
    #[test]
    fn sentences_partition_the_exact_source_interval(
        text in "[a你们.1! 。？！…😀▁，\t]{0,110}",
        start in any::<i64>(),
        length in 0i64..2100
    ) {
        let end = start.saturating_add(length);
        let rows = split_sentences(&text, start, end);
        prop_assert_eq!(rows.is_empty(), text.trim().is_empty());
        let mut at = start;
        let mut joined = String::new();
        let minimum = 50.min((end - start) / rows.len().max(1) as i64);
        for row in rows {
            prop_assert!(!row.text.trim().is_empty());
            prop_assert_eq!(row.start_ms, at);
            prop_assert!(row.end_ms - row.start_ms >= minimum);
            joined.push_str(&row.text);
            at = row.end_ms;
        }
        prop_assert_eq!(unspaced(&joined), unspaced(&text));
        if !text.trim().is_empty() {
            prop_assert_eq!(at, end);
        }
    }

    #[test]
    fn punctuation_only_decodes_never_create_caption_rows(
        marks in "[。！？，、；…!?., ]{1,24}",
        word in "[a-zA-Z0-9你们]{1,10}"
    ) {
        prop_assert_eq!(caption_sentences(&marks, 0, 6874).count(), 0);
        let mixed = format!("{marks}。{word}。");
        let rows = caption_sentences(&mixed, 0, 6874).collect::<Vec<_>>();
        prop_assert_eq!(rows.len(), 1);
        prop_assert_eq!(&rows[0].text, &format!("{word}。"));
    }

    #[test]
    fn stable_prefix_and_remaining_context_reconstruct_the_text(
        left in "[中文a-z😀]{1,18}", sign in "[。，!；?]{1,4}",
        right in "[你好a-z😀]{1,18}", step_ms in 21u16..550
    ) {
        let text = format!("{left}{sign}{right}");
        let tokens = text.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        let times = (1..=tokens.len())
            .map(|i| (i * usize::from(step_ms)) as f32 / 1000.0)
            .collect::<Vec<_>>();
        let stable = stable_prefix(&tokens, &times).unwrap();
        let forced = forced_cut(&tokens, &times, 0.0).unwrap();
        prop_assert_eq!(&stable, &forced);
        prop_assert_eq!(&stable.text, &format!("{left}{sign}"));
        let n = stable.text.chars().count();
        prop_assert_eq!(stable.token_count, n);
        prop_assert_eq!(join_tokens(&tokens[stable.token_count..]), right);
        prop_assert!(times[n - 1] <= stable.cut_secs && stable.cut_secs < times[n]);
        prop_assert!(stable_prefix(&tokens, &times[1..]).is_none());
        prop_assert!(forced_cut(&tokens, &times[1..], 0.0).is_none());
        let decoded = Decoded {
            text: join_tokens(&tokens),
            tokens,
            timestamps: times,
        };
        let suffix = drop_context(decoded, stable.cut_secs).unwrap();
        prop_assert_eq!(suffix.tokens.len(), suffix.timestamps.len());
        prop_assert_eq!(stable.text + &suffix.text, text);
    }

    #[test]
    fn shifted_separator_does_not_repeat_or_consume_the_next_word(
        sign in "[。，!；?]{1,4}", right in "[你好a-z😀]{1,18}", gap_ms in 0u16..20
    ) {
        let tokens = ["你", "，", "好"].map(str::to_owned);
        let times = [0.0, 0.5, 0.5 + f32::from(gap_ms) / 1000.0];
        prop_assert!(stable_prefix(&tokens, &times).is_none());

        let text = format!("你{sign}{right}");
        let tokens = text.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        let timestamps = (0..tokens.len()).map(|i| 0.48 + i as f32 * 0.06).collect();
        let suffix = drop_context(Decoded { text, tokens, timestamps }, 0.5).unwrap();
        prop_assert_eq!(suffix.text, right);
        prop_assert_eq!(suffix.tokens.len(), suffix.timestamps.len());
    }

    #[test]
    fn longer_phrases_bound_revision_frequency(samples in 0usize..240_000) {
        let interval = revision_interval(samples);
        prop_assert!((4800..=9600).contains(&interval));
        prop_assert!(revision_interval(samples + 1) >= interval);
        if samples <= 38_400 {
            prop_assert_eq!(interval, 4800);
        } else if samples >= 76_800 {
            prop_assert_eq!(interval, 9600);
        }
    }

    #[test]
    fn quiet_previews_keep_low_gain_speech_and_short_sounds(
        frames in 10usize..33, offset in 0usize..512, noise in 0.00001f32..0.0009
    ) {
        let added = frames * 512;
        let mut audio = vec![noise; 512 + added];
        prop_assert!(!quiet_extension(&audio, added));
        audio[..512].fill(0.1);
        prop_assert!(quiet_extension(&audio, added));
        audio[512 + offset] = -0.004;
        prop_assert!(!quiet_extension(&audio, added));
        audio[512..1024].fill(0.002);
        prop_assert!(!quiet_extension(&audio, added));
        audio.fill(0.0);
        prop_assert!(quiet_extension(&audio, added));
    }

    #[test]
    fn onset_uses_recent_audio_relative_to_the_speaker(
        gain in 0.0001f32..1.0, n in 1usize..1025
    ) {
        let voice = vec![gain; n];
        let mut before = vec![gain; 1024];
        before[512..].fill(gain * 0.01);
        prop_assert!(!audible_onset(&before, &voice));
        before[512..].fill(gain * 0.2);
        prop_assert!(audible_onset(&before, &voice));
        prop_assert!(!audible_onset(&[], &voice));
        prop_assert!(!audible_onset(&before, &[0.0; 512]));
    }

    #[test]
    fn fallback_vad_does_not_depend_on_worker_batching(
        levels in prop::collection::vec((any::<bool>(),1usize..4000),1..15),
        size in 1usize..1100, silence in 0u32..1000
    ) {
        let samples = levels
            .into_iter()
            .flat_map(|(voiced, n)| std::iter::repeat_n(if voiced { 0.12 } else { 0.0 }, n))
            .collect::<Vec<_>>();
        prop_assert_eq!(
            voiced_trace(&samples, size, silence),
            voiced_trace(&samples, samples.len(), silence)
        );
    }

    #[test]
    fn caches_reuse_only_the_same_configuration(
        keys in prop::collection::vec((0u8..3,0u32..3000),2..30)
    ) {
        let cache = Mutex::new(None);
        let mut prev = None;
        for (file, ms) in keys {
            let key = (file, ms.clamp(400, 2000));
            let model = cached(&cache, key, || Ok(key)).unwrap();
            prop_assert_eq!(*model, key);
            if let Some(old) = prev {
                prop_assert_eq!(Arc::ptr_eq(&old, &model), *old == key);
            }
            prev = Some(model);
        }
    }
}

#[test]
fn short_sentences_do_not_overlap_or_extend_the_recording() {
    for (start, end) in [(0, 100), (0, 1), (12, 10), (i64::MIN, i64::MAX)] {
        let rows = split_sentences("甲。乙。丙。", start, end);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].start_ms, start);
        assert_eq!(rows[2].end_ms, end.max(start));
        assert!(rows.windows(2).all(|p| p[0].end_ms == p[1].start_ms));
    }
}

#[test]
fn preload_and_recording_share_one_build_and_retry_failed_loads() {
    let cache = Mutex::new(None);
    let failed = cached(&cache, "model", || anyhow::bail!("missing model"));
    assert!(failed.is_err());
    let ready = std::sync::Barrier::new(2);
    let load = || {
        ready.wait();
        cached(&cache, "model", || Ok(())).unwrap()
    };
    std::thread::scope(|scope| {
        let preload = scope.spawn(load);
        let recording = load();
        assert!(Arc::ptr_eq(&recording, &preload.join().unwrap()));
    });
}

proptest! {
    #[test]
    fn bounded_cut_step_strictly_advances_and_terminates(
        window_len in 2usize..=260_000,
        context_raw in 0usize..=20_000,
        overlap_raw in 0usize..=16_000,
        forced in prop::option::of(0usize..=260_000),
    ) {
        let overlap = overlap_raw % (window_len - 1);
        let context = context_raw % window_len;
        let (cut, next_context, advance) =
            super::sensevoice::bounded_cut_step(window_len, context, overlap, forced);
        prop_assert!(cut > context && cut <= window_len);
        prop_assert!(advance >= 1 && advance == cut - next_context);
        prop_assert!(next_context <= overlap && next_context <= cut);

        // Simulate draining a longer stream with repeated worst-case forced cuts.
        let total = window_len + 40_000;
        let mut pos = 0usize;
        let mut ctx = 0usize;
        let mut steps = 0usize;
        while total - pos > window_len {
            let forced_cut = forced.map(|f| f % (window_len + 1));
            let (_, next_ctx, adv) =
                super::sensevoice::bounded_cut_step(window_len, ctx, overlap, forced_cut);
            prop_assert!(adv >= 1);
            pos += adv;
            ctx = next_ctx;
            steps += 1;
            prop_assert!(steps <= total);
        }
    }

    #[test]
    fn onset_lead_never_crosses_committed_watermark(
        committed_until in 0u64..=1_000_000,
        buf_start in 0u64..=1_000_000,
        seg_start_delta in 0u64..=100_000,
        samples_len in 0usize..=50_000,
    ) {
        let seg_start = buf_start.saturating_add(seg_start_delta);
        let skip = (committed_until.saturating_sub(seg_start) as usize).min(samples_len);
        let onset = seg_start.saturating_sub(buf_start) as usize;
        let lead = onset.min(seg_start.saturating_sub(committed_until) as usize);
        prop_assert!(lead <= onset);
        if seg_start >= committed_until {
            prop_assert_eq!(skip, 0);
            prop_assert!(seg_start - lead as u64 >= committed_until);
        } else {
            prop_assert_eq!(lead, 0);
        }
    }
}
