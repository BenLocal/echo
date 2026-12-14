//! Application data directory layout and atomic `config.json` persistence.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use directories::ProjectDirs;
use ring::aead::{self, AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::types::{AppConfig, SettingsMap};

const ASR_FIELDS: [&str; 7] = [
    "asrMode",
    "localModel",
    "vadSilenceMs",
    "cloudProvider",
    "cloudEndpoint",
    "cloudApiKey",
    "cloudPluginSettings",
];
const LEGACY_PLUGIN_FIELDS: [(&str, &str); 3] = [
    ("iflytekEndpoint", "endpoint"),
    ("iflytekApiKey", "apiKey"),
    ("iflytekApiSecret", "apiSecret"),
];
const ENCRYPTED_ASR_FIELD: &str = "encryptedAsr";
const ASR_KEY_FILE: &str = "asr-config.key";
const ASR_FORMAT_VERSION: u8 = 1;
const ASR_AAD: &[u8] = b"Echo ASR config v1";

#[derive(Serialize, Deserialize)]
struct EncryptedAsr {
    version: u8,
    data: String,
}

// NSH exposes its app directory only on the engine thread. Keep the
// resolved default available to recording, download and preload workers.
static DEFAULT_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub(crate) fn default_data_dir() -> Option<&'static Path> {
    DEFAULT_DATA_DIR.get().map(PathBuf::as_path)
}

/// Resolves the root `<app_data_dir>` for Echo and ensures subdirectories exist.
pub fn resolve_data_dir() -> Result<PathBuf> {
    if let Ok(env_dir) = std::env::var("ECHO_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            ensure_layout(&p)?;
            return Ok(p);
        }
    }

    let dir = nsh_core::data_dir()
        .or_else(|| ProjectDirs::from("dev", "echo", "Echo").map(|p| p.data_dir().to_owned()))
        .context("failed to determine platform application data directory")?;
    ensure_layout(&dir)?;
    let _ = DEFAULT_DATA_DIR.set(dir.clone());
    Ok(dir)
}

/// Creates `<app_data_dir>`, `<app_data_dir>/audio`, and `<app_data_dir>/models`.
pub fn ensure_layout(data_dir: &Path) -> Result<()> {
    for dir in [
        data_dir.to_path_buf(),
        data_dir.join("audio"),
        data_dir.join("models"),
    ] {
        fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    }
    Ok(())
}

/// Loads `config.json` and migrates legacy ASR settings in place.
pub fn load_config(data_dir: &Path) -> Result<AppConfig> {
    let path = data_dir.join("config.json");
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(AppConfig::default()),
        Err(err) => return Err(err).context("无法读取 Echo 配置文件"),
    };
    let mut document: Map<String, Value> =
        serde_json::from_slice(&raw).context("Echo 配置文件格式无效")?;
    let asr_fields = ASR_FIELDS
        .into_iter()
        .chain(LEGACY_PLUGIN_FIELDS.map(|(old, _)| old));
    let contains_plaintext = asr_fields.clone().any(|field| document.contains_key(field));
    if let Some(encrypted) = document.remove(ENCRYPTED_ASR_FIELD) {
        let encrypted = serde_json::from_value(encrypted).context("转写配置密文格式无效")?;
        let mut asr = decrypt_asr(data_dir, encrypted)?;
        for field in asr_fields {
            document.remove(field);
            if let Some(value) = asr.remove(field) {
                document.insert(field.to_owned(), value);
            }
        }
    }

    let mut contains_legacy_plugin = false;
    let mut legacy_settings = echo_asr_provider::CloudSettings::new();
    for (old, key) in LEGACY_PLUGIN_FIELDS {
        if let Some(value) = document.remove(old) {
            contains_legacy_plugin = true;
            if let Some(value) = serde_json::from_value::<Option<String>>(value)
                .context("旧版云端转写配置内容无效")?
            {
                legacy_settings.insert(key.to_owned(), value);
            }
        }
    }
    let mut values = config_object(&AppConfig::default())?;
    values.extend(document);
    let mut config: AppConfig =
        serde_json::from_value(Value::Object(values)).context("Echo 配置内容无效")?;
    if !legacy_settings.is_empty() {
        config
            .cloud_plugin_settings
            .0
            .entry("讯飞转写".to_owned())
            .or_insert(SettingsMap(legacy_settings));
    }
    if contains_plaintext || contains_legacy_plugin {
        save_config(data_dir, &config).context("无法迁移转写配置")?;
    }
    Ok(config)
}

/// Atomically persists `config.json` with its ASR settings encrypted.
pub fn save_config(data_dir: &Path, config: &AppConfig) -> Result<()> {
    ensure_layout(data_dir)?;
    let path = data_dir.join("config.json");
    let mut document = config_object(config)?;
    let asr: Map<String, Value> = ASR_FIELDS
        .into_iter()
        .filter_map(|field| {
            document
                .remove(field)
                .map(|value| (field.to_owned(), value))
        })
        .collect();
    let encrypted = encrypt_asr(data_dir, &asr)?;
    document.insert(
        ENCRYPTED_ASR_FIELD.to_owned(),
        serde_json::to_value(encrypted)?,
    );
    let mut pending =
        tempfile::NamedTempFile::new_in(data_dir).context("failed to create configuration file")?;
    serde_json::to_writer_pretty(&mut pending, &document)
        .context("failed to write configuration")?;
    pending
        .as_file()
        .sync_all()
        .context("failed to sync configuration")?;
    pending
        .persist(&path)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

fn config_object(config: &AppConfig) -> Result<Map<String, Value>> {
    let Value::Object(object) = serde_json::to_value(config)? else {
        anyhow::bail!("Echo 配置必须为 JSON 对象");
    };
    Ok(object)
}

fn encrypt_asr(data_dir: &Path, asr: &Map<String, Value>) -> Result<EncryptedAsr> {
    let rng = SystemRandom::new();
    let mut nonce = [0; aead::NONCE_LEN];
    rng.fill(&mut nonce)
        .map_err(|_| anyhow!("无法生成转写配置随机数"))?;
    let key = asr_key(&load_or_create_key(data_dir, &rng)?)?;
    let mut body = serde_json::to_vec(asr)?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(ASR_AAD),
        &mut body,
    )
    .map_err(|_| anyhow!("无法加密转写配置"))?;
    let mut payload = nonce.to_vec();
    payload.extend(body);
    Ok(EncryptedAsr {
        version: ASR_FORMAT_VERSION,
        data: STANDARD.encode(payload),
    })
}

fn decrypt_asr(data_dir: &Path, encrypted: EncryptedAsr) -> Result<Map<String, Value>> {
    ensure!(
        encrypted.version == ASR_FORMAT_VERSION,
        "不支持的转写配置加密版本"
    );
    let mut payload = STANDARD
        .decode(encrypted.data)
        .context("转写配置密文格式无效")?;
    let (nonce, body) = payload
        .split_at_mut_checked(aead::NONCE_LEN)
        .context("转写配置密文不完整")?;
    let nonce =
        Nonce::try_assume_unique_for_key(nonce).map_err(|_| anyhow!("转写配置随机数无效"))?;
    let key_bytes = fs::read(data_dir.join(ASR_KEY_FILE)).context("无法读取转写配置密钥")?;
    let plaintext = asr_key(&key_bytes)?
        .open_in_place(nonce, Aad::from(ASR_AAD), body)
        .map_err(|_| anyhow!("无法解密转写配置，请检查配置文件和密钥是否匹配"))?;
    serde_json::from_slice(plaintext).context("转写配置内容无效")
}

fn asr_key(bytes: &[u8]) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| anyhow!("转写配置密钥无效"))
}

fn load_or_create_key(data_dir: &Path, rng: &SystemRandom) -> Result<Vec<u8>> {
    let path = data_dir.join(ASR_KEY_FILE);
    match fs::read(&path) {
        Ok(key) => return Ok(key),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err).context("无法读取转写配置密钥"),
    }
    let mut key = vec![0; AES_256_GCM.key_len()];
    rng.fill(&mut key)
        .map_err(|_| anyhow!("无法生成转写配置密钥"))?;
    // Named temporary files use owner-only permissions on Unix.
    let mut pending = tempfile::NamedTempFile::new_in(data_dir).context("无法创建转写配置密钥")?;
    pending.write_all(&key).context("无法写入转写配置密钥")?;
    pending
        .as_file()
        .sync_all()
        .context("无法保存转写配置密钥")?;
    let key = match pending.persist_noclobber(path.as_path()) {
        Ok(_) => Ok(key),
        Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
            fs::read(path).context("无法读取转写配置密钥")
        }
        Err(err) => Err(err.error).context("无法保存转写配置密钥"),
    }?;
    #[cfg(unix)]
    fs::File::open(data_dir)
        .and_then(|dir| dir.sync_all())
        .context("无法同步转写配置密钥目录")?;
    Ok(key)
}

/// Computes total byte size of all regular files in a directory recursively.
pub fn dir_byte_size(dir: &Path) -> i64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total: i64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total += meta.len() as i64;
            } else if meta.is_dir() {
                total += dir_byte_size(&path);
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn partial_legacy_configuration_round_trips_and_bit_flips_are_rejected(
            api in ".{0,32}", secret in proptest::option::of(".{0,32}"),
            bit in any::<u16>(), toggle in proptest::option::of(any::<bool>())
        ) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.json");
            let legacy = serde_json::json!({"cloudApiKey":api, "iflytekApiSecret":secret,"echoCancellation":toggle});
            fs::write(&path, legacy.to_string()).unwrap();
            let config = load_config(dir.path()).unwrap();
            prop_assert_eq!(
                config,
                AppConfig {
                    cloud_api_key: api,
                    cloud_plugin_settings: SettingsMap(secret.into_iter().map(|value| {
                        ("讯飞转写".into(), SettingsMap([("apiSecret".into(), value)].into()))
                    }).collect()),
                    echo_cancellation: toggle,
                    ..Default::default()
                }
            );
            let mut disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            prop_assert!(ASR_FIELDS.iter().all(|&k| disk.get(k).is_none()));
            let field = &mut disk[ENCRYPTED_ASR_FIELD]["data"];
            let mut data = STANDARD.decode(field.as_str().unwrap()).unwrap();
            let byte = usize::from(bit / 8) % data.len();
            data[byte] ^= 1 << (bit % 8);
            *field = Value::String(STANDARD.encode(data));
            let modified = serde_json::to_vec(&disk).unwrap();
            fs::write(&path, &modified).unwrap();
            prop_assert!(load_config(dir.path()).is_err());
            prop_assert_eq!(fs::read(&path).unwrap(), modified);
        }
    }

    #[test]
    fn migrates_plaintext_asr_and_keeps_existing_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy = serde_json::json!({
            "theme": "light",
            "asrMode": "cloud",
            "cloudEndpoint": "ws://fixture.example/transcribe",
            "cloudApiKey": "fixture-cloud-key",
            "iflytekApiKey": "fixture-ist-key",
            "iflytekApiSecret": "fixture-ist-secret"
        });
        fs::write(&path, legacy.to_string()).unwrap();

        let config = load_config(dir.path()).unwrap();
        let migrated = fs::read_to_string(&path).unwrap();
        let disk: Map<String, Value> = serde_json::from_str(&migrated).unwrap();
        assert_eq!(disk["theme"], "light");
        assert!(
            ASR_FIELDS
                .into_iter()
                .chain(LEGACY_PLUGIN_FIELDS.map(|(old, _)| old))
                .all(|field| !disk.contains_key(field))
        );
        assert!(disk.contains_key(ENCRYPTED_ASR_FIELD));
        assert!(!migrated.contains("fixture"));
        assert_eq!(config.asr_mode, "cloud");
        assert_eq!(config.cloud_endpoint, "ws://fixture.example/transcribe");
        assert_eq!(config.cloud_api_key, "fixture-cloud-key");
        assert_eq!(config.cloud_plugin_settings.0.len(), 1);
        let settings = &config.cloud_plugin_settings.0["讯飞转写"].0;
        assert_eq!(settings["apiKey"], "fixture-ist-key");
        assert_eq!(settings["apiSecret"], "fixture-ist-secret");
        assert_eq!(load_config(dir.path()).unwrap(), config);

        let key_path = dir.path().join(ASR_KEY_FILE);
        let key = fs::read(&key_path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        save_config(dir.path(), &config).unwrap();
        assert_eq!(fs::read(key_path).unwrap(), key);
        assert_ne!(fs::read_to_string(path).unwrap(), migrated);
        assert_eq!(load_config(dir.path()).unwrap(), config);
    }

    #[test]
    fn migrates_previously_encrypted_plugin_settings() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = serde_json::json!({
            "cloudProvider": "Deepgram WS",
            "cloudApiKey": "builtin-key",
            "iflytekEndpoint": "ws://fixture.example",
            "iflytekApiKey": "plugin-key",
            "iflytekApiSecret": "plugin-secret"
        });
        let encrypted = encrypt_asr(dir.path(), legacy.as_object().unwrap()).unwrap();
        let path = dir.path().join("config.json");
        let original = serde_json::json!({ ENCRYPTED_ASR_FIELD: encrypted }).to_string();
        fs::write(&path, &original).unwrap();

        let config = load_config(dir.path()).unwrap();
        assert_eq!(config.cloud_provider, "Deepgram WS");
        assert_eq!(config.cloud_api_key, "builtin-key");
        let settings = &config.cloud_plugin_settings.0["讯飞转写"].0;
        assert_eq!(settings["endpoint"], "ws://fixture.example");
        assert_eq!(settings["apiKey"], "plugin-key");
        assert_eq!(settings["apiSecret"], "plugin-secret");
        let migrated = fs::read_to_string(&path).unwrap();
        assert_ne!(migrated, original);
        assert_eq!(load_config(dir.path()).unwrap(), config);
        assert_eq!(fs::read_to_string(&path).unwrap(), migrated);
    }

    #[test]
    fn rejects_modified_or_unreadable_ciphertext_without_replacing_it() {
        let dir = tempfile::tempdir().unwrap();
        save_config(dir.path(), &AppConfig::default()).unwrap();
        let path = dir.path().join("config.json");
        let original = fs::read(&path).unwrap();
        let mut modified: Value = serde_json::from_slice(&original).unwrap();
        let field = &mut modified[ENCRYPTED_ASR_FIELD]["data"];
        let mut ciphertext = STANDARD.decode(field.as_str().unwrap()).unwrap();
        *ciphertext.last_mut().unwrap() ^= 1;
        *field = Value::String(STANDARD.encode(ciphertext));
        let modified = serde_json::to_vec(&modified).unwrap();
        fs::write(&path, &modified).unwrap();
        assert!(load_config(dir.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), modified);

        fs::write(&path, &original).unwrap();
        let key_path = dir.path().join(ASR_KEY_FILE);
        fs::remove_file(&key_path).unwrap();
        assert!(load_config(dir.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!key_path.exists());
    }
}
