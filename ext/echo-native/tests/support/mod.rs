use proptest::test_runner::{Config, FileFailurePersistence};

/// Integration tests have no lib.rs parent. Keep each suite's minimal failures
/// beside its source, and allow PROPTEST_CASES to raise the count for a soak run.
pub fn cases(count: u32) -> Config {
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = count;
    }
    config.failure_persistence = Some(Box::new(FileFailurePersistence::WithSource(
        "proptest-regressions",
    )));
    config
}
