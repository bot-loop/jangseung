//! 규칙으로 고르기(`route: rules`, ADR-349, #1806)의 **규칙 파일 읽기와 캐시**. Node `readBackendRules`(`apps/studio/lib/server/backend-rules.ts`)를 같은 갈래로 옮겼다.
//! 형식 검사·매칭·고르기는 `jangseung_guard::backend_rules`(Node와 같은 벡터로 묶었다)가 하고, 고르는 흐름(로그인 확인 포함)은 `create.rs`의 `check_rules`가 한다.
//!
//! 파일 자리: `path.resolve(JANGSEUNG_BACKEND_RULES_FILE ?? pickCachePath(homedir(), 'backend-rules.json'))`.
//! Node가 하는 일과 이 엔진이 하는 일
//! | 갈래 | Node | 이 엔진 |
//! |---|---|---|
//! | 파일 없음(`ENOENT`) | 빈 규칙, **캐시** | 같다 |
//! | 그 밖의 읽기 오류(폴더·권한·`ENOTDIR`) | 빈 규칙 + 까닭, 캐시하지 않음(다음 요청이 다시 읽는다) | 같다 |
//! | 깨진 JSON·형식 오류·허용 목록을 읽지 못함 | 빈 규칙 + 까닭, **캐시** | 같다 |
//! | 검사를 지난 규칙 | 그 규칙, **캐시** | 같다 |
//! | 캐시가 있으면 | 파일을 다시 읽지 않는다(서버가 살아 있는 동안. Node는 규칙 저장 라우트가 캐시를 바꾸지만 이 엔진에는 그 라우트가 없다) | 같다 |
//! | 상대 경로·빈 값(`path.resolve`가 Node의 작업 폴더 기준), 홈을 모름 | 그 자리를 읽는다 | 모름(501), **계속 모름** |
//! | 일반 파일·폴더가 아님(FIFO 등: Node는 막힌다), 4MiB 넘음, 읽는 방식이 갈릴 수 있는 글자, 너무 깊은 JSON | 읽은 대로 | 모름(501), **계속 모름** |
//!
//! "계속 모름": Node라면 그때 읽은 것을 캐시해 뒤의 요청도 그것으로 고른다. 이 엔진은 그 값을 모르므로 서버가 살아 있는 동안 규칙으로 고르기를 모두 501로 닫는다
//! (뒤에 파일이 바뀌어 읽을 수 있게 되어도 Node의 캐시와 다를 수 있어 읽지 않는다).
//! 읽기와 캐시 쓰기는 한 잠금 아래 `spawn_blocking` 안에서 끝까지 한다: 요청이 끊겨 Future가 버려져도 Node처럼 캐시는 채워진다(Node는 요청이 끊겨도 같은 요청 안에서 동기로 읽는다).
use std::io::Read;
use std::sync::{Arc, Mutex};

use jangseung_guard::backend_rules::{BackendRules, RulesText};

use crate::auth::{self, Env};

/// 읽을 파일의 상한. 규칙은 50개까지라 정상 파일은 수십 KB를 넘지 않는다
const MAX_RULES_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// 서버마다 하나인 캐시(Node 모듈의 `cache`)
#[derive(Debug, Default)]
pub struct RulesCache(Mutex<Cached>);

#[derive(Debug, Default, Clone)]
enum Cached {
    #[default]
    NotRead,
    Known(Arc<BackendRules>),
    /// Node와 같게 읽는다고 확신할 수 없었다(까닭은 서버 로그용)
    Unknown(String),
}

/// 한 번 읽은 결과(캐시할지 함께)
enum Outcome {
    Cache(Cached),
    /// Node가 캐시하지 않는 읽기 오류: 이번에는 빈 규칙
    Uncached(String),
}

/// 규칙(`readBackendRules().rules`). `Err`는 Node와 같게 읽는다고 확신할 수 없다는 뜻이다(부르는 쪽이 501로 닫는다)
pub async fn read(cache: &Arc<RulesCache>, env: &Env) -> Result<Arc<BackendRules>, String> {
    let (cache, env) = (cache.clone(), env.clone());
    tokio::task::spawn_blocking(move || read_blocking(&cache, &env)).await.unwrap_or_else(|error| Err(format!("규칙 파일을 읽는 일이 비정상으로 끝났습니다: {error}")))
}

fn read_blocking(cache: &RulesCache, env: &Env) -> Result<Arc<BackendRules>, String> {
    // 잠금이 독으로 바뀌었으면(읽는 중 패닉) 안의 값을 그대로 쓴다: 패닉은 캐시를 쓰기 전에만 날 수 있어 `NotRead`나 앞서 쓴 값이다
    let mut slot = cache.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match &*slot {
        Cached::Known(rules) => return Ok(rules.clone()),
        Cached::Unknown(reason) => return Err(reason.clone()),
        Cached::NotRead => {}
    }
    match read_file(env) {
        Outcome::Cache(cached) => {
            *slot = cached.clone();
            match cached {
                Cached::Known(rules) => Ok(rules),
                Cached::Unknown(reason) => Err(reason),
                Cached::NotRead => unreachable!("읽은 뒤에는 NotRead가 아니다"),
            }
        }
        Outcome::Uncached(reason) => {
            eprintln!("[b-studio 앞단] 규칙 파일을 읽지 못해 이번 요청은 규칙 없이 고릅니다(Node와 같다): {reason}");
            Ok(Arc::new(BackendRules::default()))
        }
    }
}

/// `filePath()`: 절대 경로만 받는다(`path.resolve`로 고른 글자). 상대 경로·빈 값은 Node의 작업 폴더에 달려 있어 모른다
fn file_path(env: &Env) -> Result<String, String> {
    let raw = match env.get("JANGSEUNG_BACKEND_RULES_FILE") {
        Some(value) => value.to_owned(),
        None => {
            let Some(home) = auth::home_dir(env) else { return Err("JANGSEUNG_BACKEND_RULES_FILE이 없고 홈 폴더를 알 수 없습니다".to_owned()) };
            jangseung_guard::data_dir::pick_cache(&home, "backend-rules.json")
        }
    };
    if !raw.starts_with('/') {
        return Err("규칙 파일 자리가 상대 경로입니다: Node는 작업 폴더가 달라 같은 자리를 가리킨다고 확신할 수 없습니다".to_owned());
    }
    Ok(auth::path_resolve(&raw, "/"))
}

fn unknown(reason: impl Into<String>) -> Outcome {
    Outcome::Cache(Cached::Unknown(reason.into()))
}

fn read_file(env: &Env) -> Outcome {
    let path = match file_path(env) {
        Ok(path) => path,
        Err(reason) => return unknown(reason),
    };
    // 일반 파일이 아닌 자리(FIFO·장치)는 열면 막힐 수 있다(Node의 `readFileSync`는 막힌다): 열기 전에 본다. 링크는 따라간다(Node도 따라간다)
    match std::fs::metadata(&path) {
        Ok(meta) if !meta.is_file() && !meta.is_dir() => return unknown("규칙 파일 자리가 일반 파일이 아닙니다"),
        _ => {}
    }
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        // `ENOENT`만 "없다"(캐시한다). `ENOTDIR`·권한 등은 Node도 캐시하지 않는다
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Outcome::Cache(Cached::Known(Arc::new(BackendRules::default()))),
        Err(error) => return Outcome::Uncached(format!("규칙 파일을 열지 못했습니다({:?})", error.kind())),
    };
    let mut bytes = Vec::new();
    // 폴더는 열리지만 읽으면 `EISDIR`이다(Node도 그 오류로 캐시하지 않는다)
    if let Err(error) = file.take(MAX_RULES_FILE_BYTES + 1).read_to_end(&mut bytes) {
        return Outcome::Uncached(format!("규칙 파일을 읽지 못했습니다({:?})", error.kind()));
    }
    if bytes.len() as u64 > MAX_RULES_FILE_BYTES {
        return unknown("규칙 파일이 너무 커서 읽지 않았습니다(상한 4MiB)");
    }
    // `readFileSync(file, 'utf8')`: 잘못된 UTF-8은 U+FFFD가 되고(그 글자가 값에 있으면 `parse_rules_text`가 모른다) BOM은 남는다(JSON.parse가 거절한다)
    let text = String::from_utf8_lossy(&bytes);
    // `parseBackendRules(JSON.parse(raw), deps.allowed())`: 허용 목록을 읽지 못하면(서버 설정이 틀림) Node도 던져 규칙 없이 고른다
    let allowed = super::create::allowed_list(env);
    match jangseung_guard::backend_rules::parse_rules_text(&text, allowed.as_deref().map_err(Clone::clone)) {
        RulesText::Rules(rules) => Outcome::Cache(Cached::Known(Arc::new(rules))),
        RulesText::Broken(reason) => {
            eprintln!("[b-studio 앞단] 저장한 규칙을 쓰지 못해 규칙 없이 고릅니다(Node와 같다): {reason}");
            Outcome::Cache(Cached::Known(Arc::new(BackendRules::default())))
        }
        RulesText::Unknown(reason) => unknown(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(file: &std::path::Path) -> Env {
        Env::from_pairs([("JANGSEUNG_BACKEND_RULES_FILE", file.to_str().unwrap()), ("JANGSEUNG_MODE", "claude-code"), ("JANGSEUNG_BACKENDS", "codex")])
    }

    fn read_now(cache: &RulesCache, env: &Env) -> Result<Arc<BackendRules>, String> {
        read_blocking(cache, env)
    }

    #[test]
    fn 없는_파일은_빈_규칙으로_캐시해_뒤에_생겨도_읽지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.json");
        let (cache, env) = (RulesCache::default(), env_with(&file));
        assert_eq!(*read_now(&cache, &env).unwrap(), BackendRules::default());
        std::fs::write(&file, r#"{"rules":[{"backend":"codex"}]}"#).unwrap();
        assert_eq!(*read_now(&cache, &env).unwrap(), BackendRules::default());
    }

    #[test]
    fn 읽은_규칙은_캐시해_파일이_바뀌어도_그대로다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.json");
        std::fs::write(&file, r#"{"rules":[{"backend":"codex"}]}"#).unwrap();
        let (cache, env) = (RulesCache::default(), env_with(&file));
        assert_eq!(read_now(&cache, &env).unwrap().rules.len(), 1);
        std::fs::write(&file, r#"{"rules":[]}"#).unwrap();
        assert_eq!(read_now(&cache, &env).unwrap().rules.len(), 1);
    }

    #[test]
    fn 깨진_파일은_빈_규칙으로_캐시한다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.json");
        std::fs::write(&file, "{").unwrap();
        let (cache, env) = (RulesCache::default(), env_with(&file));
        assert_eq!(*read_now(&cache, &env).unwrap(), BackendRules::default());
        std::fs::write(&file, r#"{"rules":[{"backend":"codex"}]}"#).unwrap();
        assert_eq!(*read_now(&cache, &env).unwrap(), BackendRules::default());
    }

    #[test]
    fn 폴더는_빈_규칙이고_캐시하지_않아_뒤에_파일이_되면_읽는다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.json");
        std::fs::create_dir(&file).unwrap();
        let (cache, env) = (RulesCache::default(), env_with(&file));
        assert_eq!(*read_now(&cache, &env).unwrap(), BackendRules::default());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, r#"{"rules":[{"backend":"codex"}]}"#).unwrap();
        assert_eq!(read_now(&cache, &env).unwrap().rules.len(), 1);
    }

    #[test]
    fn 상대_경로_일반_파일이_아닌_자리_갈릴_글자는_계속_모른다() {
        let dir = tempfile::tempdir().unwrap();
        let cache = RulesCache::default();
        let relative = Env::from_pairs([("JANGSEUNG_BACKEND_RULES_FILE", "rules.json"), ("JANGSEUNG_MODE", "claude-code")]);
        assert!(read_now(&cache, &relative).is_err());
        // 한 번 모르면 읽을 수 있는 자리로 바뀌어도 모른다(Node의 캐시와 다를 수 있다)
        let file = dir.path().join("rules.json");
        std::fs::write(&file, r#"{"rules":[]}"#).unwrap();
        assert!(read_now(&cache, &env_with(&file)).is_err());
        let empty = Env::from_pairs([("JANGSEUNG_BACKEND_RULES_FILE", ""), ("JANGSEUNG_MODE", "claude-code")]);
        assert!(read_now(&RulesCache::default(), &empty).is_err());
        let fifo = dir.path().join("fifo");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        // 열면 막히는 자리라 따로 돌려 상한을 둔다(검사가 빠지면 멈추지 않고 실패하게)
        let (sent, got) = std::sync::mpsc::channel();
        let fifo_env = env_with(&fifo);
        std::thread::spawn(move || {
            let _ = sent.send(read_now(&RulesCache::default(), &fifo_env).is_err());
        });
        assert_eq!(got.recv_timeout(std::time::Duration::from_secs(10)), Ok(true), "FIFO 자리를 열지 않고 모른다로 닫아야 한다");
        let broken_utf8 = dir.path().join("bad.json");
        std::fs::write(&broken_utf8, b"{\"rules\":[{\"backend\":\"codex\",\"model\":\"\xff\"}]}").unwrap();
        assert!(read_now(&RulesCache::default(), &env_with(&broken_utf8)).is_err());
    }

    #[test]
    fn 홈의_기본_자리와_옛_자리를_고른다() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_str().unwrap();
        let env = Env::from_pairs([("HOME", home), ("JANGSEUNG_MODE", "claude-code"), ("JANGSEUNG_BACKENDS", "codex")]);
        std::fs::create_dir_all(dir.path().join(".cache/b-studio")).unwrap();
        std::fs::write(dir.path().join(".cache/b-studio/backend-rules.json"), r#"{"fallback":{"backend":"codex"}}"#).unwrap();
        assert!(read_now(&RulesCache::default(), &env).unwrap().fallback.is_some());
        std::fs::create_dir_all(dir.path().join(".cache/jangseung")).unwrap();
        std::fs::write(dir.path().join(".cache/jangseung/backend-rules.json"), r#"{"rules":[]}"#).unwrap();
        assert!(read_now(&RulesCache::default(), &env).unwrap().fallback.is_none());
    }

    #[test]
    fn 허용_목록을_읽지_못하면_규칙_없이_캐시한다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.json");
        std::fs::write(&file, r#"{"rules":[{"backend":"claude-code"}]}"#).unwrap();
        let env = Env::from_pairs([("JANGSEUNG_BACKEND_RULES_FILE", file.to_str().unwrap()), ("JANGSEUNG_MODE", "claude-code"), ("JANGSEUNG_BACKENDS", "nope")]);
        assert_eq!(*read_now(&RulesCache::default(), &env).unwrap(), BackendRules::default());
    }
}
