//! 체크포인트 저장의 커밋 입력 조립과 호출(H6d-2a, ADR-322, #1767). `apps/studio/lib/server/sessions.ts`의 `saveCheckpoint`(2141) 중 **커밋을 부르는 앞부분**과, 부르는 쪽(8591~8594)이 만드는 기대 지문을 옮겼다:
//! 생성 파일 나누기(`expectStaged`·`expectExcluded`) → 변경 목록·생성 파일 변경 읽기 → 제목(`conventionalCommits`) → 본문·트레일러 → `commit` 호출(`expectedHead`·`hasFindSecrets`·`onCommitted`) →
//! 오류 종류 매핑(`head_moved`·`staged_mismatch`·그 밖) → 커밋이 없을 때의 생성 파일 스냅샷 갱신(`refreshExcludedSnapshot`).
//! **어디에도 잇지 않았다.** 시험이 `commit_checkpoint`를 직접 부른다. 커밋 뒤 순서(목록 앞에 더하기·`remember_git`·이벤트·알림·F3 호출)와 실패 갈래(`decide_save_failure`·되붙이기·남은 체크포인트 판정)는 d-2b가 한다.
//! 이 모듈은 결과를 타입으로 돌려줄 뿐 세션 상태를 바꾸지 않는다(진짜 git만 바꾼다).
//!
//! # 함수를 부르는 자리마다 막는 쪽인가 여는 쪽인가
//! 이 모듈은 **막는 검사를 부르는 쪽**이다: 스테이징 대조(`expectStaged`·`expectExcluded`)·`expectedHead`·시크릿 검사(`hasFindSecrets`)가 커밋 안에서 일하고, 여기서는 그 입력을 여는 쪽으로 틀리지 않게 만든다.
//! - `split_expected`(`tracked`를 생성 파일로 나누기): **막는 쪽의 입력**. 이름은 **정확히 같은 글자**로 맞춘다(넓게도 좁게도 맞추지 않는다). 커밋 안의 대조도 같은 제공자의 이름을 정확히 같은 글자로 읽는다.
//!   나눔이 어긋나면(제공자의 답이 그 사이 바뀜) 한 파일이 `expectStaged`와 실제 스테이징 사이에서 달라져 `StagedMismatch`가 된다(닫는 쪽으로 틀린다). 시험이 고정한다.
//! - `expected_head`: **막는 쪽의 입력**. 기억한 Git이 없으면 **커밋하지 않는다**(Node는 `expectedHead`를 빼고 커밋한다 — 확인하지 못한 상태를 통과로 두지 않는다).
//! - `head`(스냅샷의 마지막 체크포인트)가 `expected_head`(Git 기억)와 다르면 **커밋하지 않는다**(조사 4-2의 3). 두 기억이 다른 채로 커밋하면 뒤 단계(`refreshExcludedSnapshot`·무시된 파일 알림)가 다른 sha를 기준으로 삼는다.
//! - `hasFindSecrets`: **늘 켠다**(결정 D1). 시크릿을 쥔 세션이면 훅 세트가 `findSecrets`에 답하지 않아 커밋은 `Hook` 오류로 실패한다(fail-closed). 켜기 거름이 풀리는 날에도 조용히 열리지 않는다.
//!   진짜 세션의 저장(`commit_session_checkpoint`)은 훅의 `findSecrets`를 **그 시점의 시크릿 선언**(만들 때 쥔 시크릿 ∪ 기억한 마지막 체크포인트의 커밋 판·생성 파일 스냅샷 ∪ 작업 복사본의 studio.yaml)이
//!   없음을 확인한 뒤에만 답하게 감싼다(#1879, ADR-356). 이 엔진은 시크릿 값을 쥐지 않아 값으로 찾을 수 없으므로 선언이 있거나 확인하지 못하면 커밋하지 않는다(`SecretsUnconfirmed`).
//!   형식 오류 예외는 없다(게이트의 누출 검사만 둔다). 커밋은 바뀐 파일이 있을 때만 `findSecrets`를 부르므로 바뀐 파일이 없으면 막지 않는다.
//! - `hasOnCommitted`: **늘 켠다**. 훅이 답하지 못하면 커밋이 HEAD에 오른 뒤라도 `Hook` 오류가 돌아오고, 그때도 `committed_sha`는 남는다(부르는 쪽이 "체크포인트가 남았나"를 알 수 있게).
//! - 트레일러의 `Workflow-Passed`: **늘 붙인다**(`passed_stages`가 필수다). 게이트 기록이 없는 저장은 있을 수 없다. Node는 `passedStages`가 없으면 트레일러를 빼고, 그러면 커밋의 마지막 방어선(ADR-131)이 꺼진다.
//! - 결과 읽기(`parse_commit_answer`): **막는 쪽**. 성공은 `ok: true`와 알아볼 수 있는 값(`null` 또는 40자리 sha를 가진 객체)일 때만이다. 알아보지 못한 종류·모양은 모두 실패다.
//!
//! # Node와 다르게 한 점
//! 1. 기억한 Git이 없으면 커밋하지 않는다(`NoGitMemory`). Node는 `expectedHead`를 빼고 커밋한다.
//! 2. 기억한 Git과 스냅샷의 마지막 체크포인트가 다르면 커밋하지 않는다(`MemoryDisagrees`). Node는 둘이 다른 순간(`snapshot.checkpoints =`와 `rememberGit` 사이)을 허용한다. d-2b가 한 효과 호출에서 둘을 함께 갱신한다(결정 D3).
//! 3. `hasFindSecrets`는 세션이 시크릿을 쥐는지와 상관없이 켠다. 쥐지 않는 세션의 훅 세트는 그 시점의 선언이 없음을 확인했을 때만 "비밀 없음"으로 답한다(#1879, ADR-356).
//!    Node는 그 시점의 선언으로 값을 구해 찾고 값이 든 파일이 있을 때만 던진다. 이 엔진은 값을 쥐지 않아 찾을 수 없으므로 선언이 있으면 값이 든 파일이 없어도 남기지 않는다(더 막는다).
//! 4. `Workflow-Passed` 트레일러는 늘 붙는다(위).
//! 5. 오류는 던지지 않고 `CommitError`로 돌려준다. 어느 오류에서도 `committed_sha`(`onCommitted`가 알려 준 sha)를 함께 준다.
//!
//! # 끊기면 무엇이 남나
//! 커밋 호출 앞의 읽기(변경 목록·생성 파일)는 읽기만 한다. 호출이 시작된 뒤 Future가 버려지면 `commit`이 어디까지 갔는지에 따라 같다: `update-ref` 전이면 체크포인트가 없고(스테이징만 남을 수 있으나 다음 `add -A`·`reset`이 바로잡는다),
//! `update-ref` 뒤면 체크포인트가 남는다. 그때 `onCommitted`가 이미 `committed_sha`를 알렸으면 부르는 쪽의 상태(`on_committed` 인자)에 남아 있다. 이 함수는 상태를 쥐지 않는다.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jangseung_guard::commit_message::{generate_commit_subject, Change};
use jangseung_guard::js_json::JsValue;
use jangseung_io::checkpoint_changes::pending_changes;
use jangseung_io::checkpoint_pending::pending_excluded_files;
use jangseung_io::checkpoint_remote::{run, Fail, Hook, Repo};
use jangseung_session::terminal_text::{checkpoint_body, checkpoint_trailers, impact_trailer};
use serde_json::{json, Value};

use super::boot_run::LiveBoot;
use super::checkpoint_hooks::{with_secrets_check, with_spec_guard, OnCommitted, SecretsCheck};
use super::close_revert::EngineRevertEffects;
use super::checkpoint_state::is_sha;
use super::serve::{locked, Shared};
use super::terminal_verification::last_checkpoint_sha;
use super::workdir_files::SPEC_FILE;

/// 그 시점의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해 체크포인트를 남기지 않았다(#1879). 서버 경로와 이름을 싣지 않는다(까닭은 서버 로그에)
pub const CHECKPOINT_SECRETS_REFUSED: &str = "작업 복사본이나 마지막 체크포인트의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해, 바뀐 파일을 시크릿 검사 없이 체크포인트로 남기지 않았습니다(까닭은 서버 로그에 있습니다)";

/// 본문·트레일러를 만드는 사실(`checkpointBody(passed, false, { unguardedWrites })`·`checkpointTrailers(passed)`의 입력). 게이트가 낸 결과에서 온다
#[derive(Clone, Debug, Default)]
pub struct CommitFacts {
    /// 검증 보고서(JSON 글). 없으면 보고서 절을 뺀다
    pub report_json: Option<String>,
    /// 보고서를 글로 만들 수 없었다(`reportJsonOf`의 `unserializable`)
    pub report_unserializable: bool,
    /// `[{stage?, name, ok, detail?}]`(JSON 글)
    pub checks_json: String,
    pub verify_attempts: f64,
    /// 에이전트 요약(Node의 `text`). 제목과 본문이 함께 읽는다
    pub summary: String,
    /// 이번 통과의 단계(`Workflow-Passed` 트레일러). **없는 저장은 없다**: 게이트를 거친 저장만 이 함수를 부른다
    pub passed_stages: Vec<String>,
    pub verify: Option<String>,
    pub incomplete: Option<String>,
    pub unguarded_writes: bool,
}

/// 커밋 입력을 만드는 데 필요한 것. 세션이 쥔 값은 부르는 쪽이 읽어 준다(엔진판 `commit_session_checkpoint`가 읽는다)
pub struct CommitInput<'a> {
    /// 요청 글(`state.request`)
    pub request: &'a str,
    pub request_is_answer: bool,
    /// `session.project.spec.checkpoints.conventionalCommits`
    pub conventional_commits: bool,
    pub facts: &'a CommitFacts,
    /// 기억한 Git의 마지막 체크포인트(`session.git?.lastCheckpoint`). 없으면 커밋하지 않는다
    pub expected_head: Option<&'a str>,
    /// 스냅샷의 마지막 체크포인트(`snapshot.checkpoints[0].sha`)
    pub head: &'a str,
}

/// 커밋 결과
#[derive(Clone, Debug, PartialEq)]
pub enum CommitOutcome {
    /// 체크포인트를 남겼다
    Committed {
        checkpoint: Value,
        sha: String,
        /// `onCommitted`가 알려 준 sha(`checkpoint.sha`와 같다)
        committed_sha: String,
        subject: String,
        /// 커밋에 실제로 붙인 트레일러(`Workflow-Passed` 등). 게이트 기록(`gatedCheckpoints`)은 **다시 만들지 않고 이것을** 읽는다(근거를 읽는 대상과 내보낸 대상이 같다)
        trailers: Vec<String>,
        /// 커밋 앞의 스냅샷 마지막 체크포인트(`head`). 무시된 파일 알림의 기준이다
        previous_head: String,
        /// `studio.yaml`이 바뀐 변경에 들었다(`specChanged`)
        spec_changed: bool,
        /// 생성 파일 중 바뀐 것(`excludedChanged`)
        excluded_changed: Vec<String>,
        /// F3 자리: `specChanged || excludedChanged.includes(SPEC_FILE)`. 다시 읽기는 d-2b가 한다
        reload_project: bool,
    },
    /// 남길 변경이 없었다. 생성 파일이 바뀌었으면 스냅샷은 이미 갱신했다
    NoChange {
        excluded_changed: Vec<String>,
        /// 스냅샷을 갱신했는가(`excludedChanged`가 비어 있지 않았다)
        refreshed: bool,
        /// F3 자리: `excludedChanged.includes(SPEC_FILE)`. 다시 읽기는 d-2b가 한다
        reload_project: bool,
    },
}

/// 커밋이 실패한 까닭. 갈래는 코어 `decide_save_failure`가 쓰는 셋(`head_moved`·`staged_mismatch`·그 밖)과 같다
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitFailure {
    /// 게이트가 도는 사이 HEAD가 움직였다(`HeadMovedError`)
    HeadMoved { expected: String, actual: String },
    /// 게이트가 본 내용과 스테이징된 내용이 다르다(`StagedMismatchError`). 체크포인트는 없고 작업 복사본은 그대로다
    StagedMismatch { files: Vec<String> },
    /// 그 밖
    Other(OtherFailure),
}

/// "그 밖"의 세부. 부르는 쪽은 모두 같은 갈래(`Rethrow`)로 다루지만 화면 글과 시험이 구별한다
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OtherFailure {
    /// 기억한 Git이 없어 확인하지 못했다
    NoGitMemory,
    /// 기억한 Git의 마지막 체크포인트와 스냅샷의 마지막 체크포인트가 다르다
    MemoryDisagrees { memory: String, snapshot: String },
    /// 본문·트레일러를 만들지 못했다
    Texts(String),
    /// 훅이 답하지 못했다(시크릿 검사·`onCommitted`·생성 파일 제공자)
    Hook,
    /// 그 시점의 studio.yaml(작업 복사본·마지막 체크포인트)이 시크릿을 선언했거나 그 선언을 확인하지 못해 시크릿 검사 없이 남기지 않았다(#1879). 까닭은 서버 로그에 있다
    SecretsUnconfirmed,
    /// 충돌
    Conflict(Vec<String>),
    /// 체크포인트 저장소의 오류 글(`CheckpointError`)
    Checkpoint(String),
    /// 파일 I/O 오류
    Io(String),
    /// 답을 읽지 못했거나 알아보지 못했다(성공으로 읽지 않는다)
    Unreadable(String),
}

/// 커밋이 실패한 결과. `committed_sha`가 있으면 **체크포인트가 HEAD에 올라간 뒤**에 실패한 것이다(부르는 쪽이 `landedCheckpoint`로 확인한다)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitError {
    pub failure: CommitFailure,
    pub committed_sha: Option<String>,
}

impl CommitError {
    fn plain(failure: CommitFailure) -> Self {
        CommitError { failure, committed_sha: None }
    }

    fn other(failure: OtherFailure) -> Self {
        Self::plain(CommitFailure::Other(failure))
    }
}

/// 사람이 읽을 글(알림·실패 요약에 쓴다). 분류는 `failure`가 한다
impl std::fmt::Display for CommitError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.failure {
            CommitFailure::HeadMoved { expected, actual } => write!(out, "HEAD가 기억한 곳({expected})에서 움직였습니다({actual}). 체크포인트를 남기지 않았습니다"),
            CommitFailure::StagedMismatch { files } => write!(out, "검증한 내용과 커밋할 내용이 다릅니다: {}", files.iter().take(20).cloned().collect::<Vec<_>>().join(", ")),
            CommitFailure::Other(other) => match other {
                OtherFailure::NoGitMemory => write!(out, "작업 복사본의 Git 상태를 기억하지 못해 확인하지 못했습니다"),
                OtherFailure::MemoryDisagrees { memory, snapshot } => write!(out, "기억한 Git({memory})과 마지막 체크포인트({snapshot})가 달라 체크포인트를 남기지 않았습니다"),
                OtherFailure::Texts(reason) => write!(out, "체크포인트 본문을 만들지 못했습니다: {reason}"),
                OtherFailure::Hook => write!(out, "체크포인트 저장의 훅이 답하지 못했습니다"),
                OtherFailure::SecretsUnconfirmed => out.write_str(CHECKPOINT_SECRETS_REFUSED),
                OtherFailure::Conflict(files) => write!(out, "충돌이 났습니다: {}", files.join(", ")),
                OtherFailure::Checkpoint(message) | OtherFailure::Io(message) | OtherFailure::Unreadable(message) => write!(out, "{message}"),
            },
        }
    }
}

fn from_fail(fail: Fail) -> CommitFailure {
    match fail {
        Fail::HeadMoved { expected, actual } => CommitFailure::HeadMoved { expected, actual },
        Fail::StagedMismatch(files) => CommitFailure::StagedMismatch { files },
        Fail::Hook => CommitFailure::Other(OtherFailure::Hook),
        Fail::Conflict(files) => CommitFailure::Other(OtherFailure::Conflict(files)),
        Fail::Checkpoint(message) => CommitFailure::Other(OtherFailure::Checkpoint(message)),
        Fail::Io(message) => CommitFailure::Other(OtherFailure::Io(message)),
    }
}

/// `tracker.tracked`를 생성 파일(`generated`)로 나눈다(8592~8593). 이름은 정확히 같은 글자로 맞춘다. 앞이 `expectStaged`, 뒤가 `expectExcluded`다
pub fn split_expected(tracked: &BTreeMap<String, String>, generated: &[String]) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let generated: HashSet<&str> = generated.iter().map(String::as_str).collect();
    let mut staged = Vec::new();
    let mut excluded = Vec::new();
    for (file, print) in tracked {
        if generated.contains(file.as_str()) {
            excluded.push((file.clone(), print.clone()));
        } else {
            staged.push((file.clone(), print.clone()));
        }
    }
    (staged, excluded)
}

/// 커밋 본문과 트레일러(`checkpointBody(passed, false, { unguardedWrites })`·`checkpointTrailers(passed)`). 영향 범위 트레일러(`Workflow-Impact`)는 게이트 기록이 있으므로 늘 읽는다
pub fn checkpoint_texts(facts: &CommitFacts) -> Result<(String, Vec<String>), String> {
    let body = checkpoint_body(facts.report_json.as_deref(), facts.report_unserializable, false, &facts.checks_json, facts.verify_attempts, &facts.summary, facts.unguarded_writes)?;
    let mut trailers = checkpoint_trailers(Some(&facts.passed_stages), facts.verify.as_deref(), facts.incomplete.as_deref());
    // 보고서를 글로 만들 수 없었으면 영향 범위를 읽을 수 없다(Node의 `reportJsonOf`가 json을 null로 둔다)
    let report = if facts.report_unserializable { None } else { facts.report_json.as_deref() };
    if let Some(impact) = impact_trailer(report, &facts.checks_json)? {
        trailers.push(impact);
    }
    Ok((body, trailers))
}

/// 제목(`conventionalCommits`이면 `generateCommitSubject`, 아니면 `요청: <요청>`)
pub fn commit_subject(input: &CommitInput<'_>, changes: &[(String, &'static str)]) -> String {
    if !input.conventional_commits {
        return format!("요청: {}", input.request);
    }
    let list: Vec<Change<'_>> = changes.iter().map(|(file, change)| Change { file, change }).collect();
    generate_commit_subject(input.request, &list, Some(&input.facts.summary), input.request_is_answer)
}

/// `checkpoint_remote::run`의 답을 읽는다. 성공은 `ok: true`와 `value`가 있을 때만이고, 알아보지 못한 모양은 모두 실패다
fn parse_answer(op: &str, answer: &str) -> Result<Value, CommitFailure> {
    let unreadable = |what: &str| CommitFailure::Other(OtherFailure::Unreadable(format!("{op}의 답을 {what}")));
    let parsed: Value = serde_json::from_str(answer).map_err(|_| unreadable("해석하지 못했습니다"))?;
    match parsed.get("ok").and_then(Value::as_bool) {
        Some(true) => parsed.get("value").cloned().ok_or_else(|| unreadable("읽지 못했습니다(값이 없습니다)")),
        Some(false) => Err(match parsed.get("kind").and_then(Value::as_str) {
            Some("head_moved") => match (parsed.get("expected").and_then(Value::as_str), parsed.get("actual").and_then(Value::as_str)) {
                (Some(expected), Some(actual)) => CommitFailure::HeadMoved { expected: expected.to_owned(), actual: actual.to_owned() },
                // HEAD가 움직였다는 사실은 읽혔다. 값이 빠져도 같은 갈래다(되돌리기가 기억한 곳으로 맞춘다)
                _ => CommitFailure::HeadMoved { expected: String::new(), actual: String::new() },
            },
            Some("staged_mismatch") => {
                let files = parsed.get("files").and_then(Value::as_array).map(|files| files.iter().filter_map(|file| file.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                CommitFailure::StagedMismatch { files }
            }
            Some("hook") => CommitFailure::Other(OtherFailure::Hook),
            Some("conflict") => CommitFailure::Other(OtherFailure::Conflict(parsed.get("conflicts").and_then(Value::as_array).map(|files| files.iter().filter_map(|file| file.as_str().map(str::to_owned)).collect()).unwrap_or_default())),
            Some("checkpoint") => CommitFailure::Other(OtherFailure::Checkpoint(parsed.get("message").and_then(Value::as_str).unwrap_or("체크포인트를 남기지 못했습니다").to_owned())),
            Some("io") => CommitFailure::Other(OtherFailure::Io(parsed.get("message").and_then(Value::as_str).unwrap_or("파일을 다루지 못했습니다").to_owned())),
            _ => unreadable("알아보지 못했습니다(알 수 없는 실패 종류입니다)"),
        }),
        None => Err(unreadable("알아보지 못했습니다(ok가 없습니다)")),
    }
}

fn pair_array(pairs: &[(String, String)]) -> Value {
    Value::Array(pairs.iter().map(|(file, print)| json!([file, print])).collect())
}

/// `run(op, …)` 입력의 저장소 부분. 생성 파일 제공자가 있다는 사실(`hasExcludedFiles`)을 꼭 넘긴다(빠지면 생성 파일 대조가 꺼진다)
pub(super) fn call_input(repo: &Repo, extra: Value) -> Value {
    let mut input = json!({
        "root": repo.root,
        "gitBin": repo.git_bin,
        "authorEmail": repo.author_email,
        "authorName": repo.author_name,
        "hasExcludedFiles": repo.has_excluded_files,
    });
    if let Some(git_dir) = &repo.git_dir {
        input["gitDir"] = json!(git_dir);
    }
    if let (Some(base), Some(more)) = (input.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    input
}

/// "남길 변경이 없다"는 답인데 `onCommitted`가 불렸으면 알 수 없는 상태다(HEAD가 움직였을 수 있다). 통과로 두지 않고, 알려 준 sha를 함께 돌려준다
fn no_change_guard(landed: Option<String>) -> Result<(), CommitError> {
    match landed {
        None => Ok(()),
        Some(sha) => Err(CommitError { failure: CommitFailure::Other(OtherFailure::Unreadable("커밋이 없다고 했지만 커밋이 HEAD에 올랐다고 알렸습니다".to_owned())), committed_sha: Some(sha) }),
    }
}

/// 커밋 성공의 값을 읽는다. 성공은 40자리 sha를 가진 체크포인트와 `onCommitted`가 알려 준 같은 sha가 **둘 다** 있을 때만이다(둘 중 하나가 없거나 다르면 알아보지 못한 것이다).
/// 실패에도 알려 준 sha는 함께 돌려준다(커밋이 HEAD에 올랐을 수 있다)
fn read_committed(value: &Value, landed: Option<String>) -> Result<(String, String), CommitError> {
    let unreadable = |reason: &str, landed: Option<String>| CommitError { failure: CommitFailure::Other(OtherFailure::Unreadable(reason.to_owned())), committed_sha: landed };
    let sha = value.get("sha").and_then(Value::as_str).filter(|sha| is_sha(sha)).map(str::to_owned);
    let (Some(sha), Some(committed)) = (sha, landed.clone()) else {
        return Err(unreadable("커밋의 결과를 알아보지 못했습니다(체크포인트의 sha 또는 커밋 알림이 없습니다)", landed));
    };
    if committed != sha {
        return Err(unreadable("커밋 알림의 sha와 체크포인트의 sha가 다릅니다", Some(committed)));
    }
    Ok((sha, committed))
}

/// 체크포인트를 남긴다. `repo`는 작업 복사본의 저장소(생성 파일 제공자를 쥔 훅을 포함해도 되고, 훅은 `build_hook`이 새로 만들어 넣는다)이고,
/// `build_hook`은 `onCommitted` 콜백을 받아 훅 세트를 만든다(엔진판은 `LiveBoot::checkpoint_hook`). `tracked`는 **생성 파일을 읽은 뒤에** 부른다(Node가 `pendingExcludedFiles()` await 뒤에 `tracker.tracked`를 읽는 순서).
/// `on_committed`는 커밋이 HEAD에 오른 순간 부르는 바깥 콜백이다(Node의 `state.committedSha = sha`). 실패하면 그 뒤 단계를 하지 않는다.
/// 같은 sha는 반환값에도 실린다. 시험 전용이다: `hasFindSecrets`를 켜므로 코어가 요구하는 `hasBeforeCommit`도 신고한다(#1911). `build_hook`이 만드는 훅 세트는 `beforeCommit`에 답해야 한다.
pub async fn commit_checkpoint(
    repo: Repo,
    build_hook: &(dyn Fn(OnCommitted) -> Hook + Sync),
    input: &CommitInput<'_>,
    tracked: &(dyn Fn() -> BTreeMap<String, String> + Sync),
    on_committed: Option<OnCommitted>,
) -> Result<CommitOutcome, CommitError> {
    commit_checkpoint_with(repo, build_hook, input, tracked, on_committed, true).await
}

/// `commit_checkpoint`와 같되 `before_commit`이 참이면 커밋 직전에 `beforeCommit` 훅으로 시크릿 찾기를 만든 근거가 그대로인지 묻는다(`hasBeforeCommit`, #1879).
/// 참이면 `build_hook`이 만드는 훅 세트가 `beforeCommit`에 답해야 한다(`with_spec_guard`). 답하지 못하면 커밋하지 않는다
pub async fn commit_checkpoint_with(
    mut repo: Repo,
    build_hook: &(dyn Fn(OnCommitted) -> Hook + Sync),
    input: &CommitInput<'_>,
    tracked: &(dyn Fn() -> BTreeMap<String, String> + Sync),
    on_committed: Option<OnCommitted>,
    before_commit: bool,
) -> Result<CommitOutcome, CommitError> {
    // 1. 확인하지 못한 상태는 통과가 아니다: 기억한 Git이 없거나 스냅샷과 다르면 커밋하지 않는다
    let Some(expected_head) = input.expected_head.filter(|head| !head.is_empty()) else {
        return Err(CommitError::other(OtherFailure::NoGitMemory));
    };
    if expected_head != input.head {
        return Err(CommitError::other(OtherFailure::MemoryDisagrees { memory: expected_head.to_owned(), snapshot: input.head.to_owned() }));
    }
    // 2. 본문·트레일러
    let (body, trailers) = checkpoint_texts(input.facts).map_err(|reason| CommitError::other(OtherFailure::Texts(reason)))?;
    // 3. `onCommitted`를 받아 둘 곳과 훅 세트. 콜백은 sha를 먼저 적고 바깥 콜백을 부른다(바깥이 실패해도 적힌 sha는 남는다)
    let landed: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = landed.clone();
    let outer = on_committed.clone();
    let callback: OnCommitted = Arc::new(move |sha: &str| {
        *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sha.to_owned());
        match &outer {
            Some(outer) => outer(sha),
            None => Ok(()),
        }
    });
    repo.hook = Some(build_hook(callback));
    let landed_sha = || landed.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let with_landed = |failure: CommitFailure| CommitError { failure, committed_sha: landed_sha() };

    // 4. 기대 지문: 생성 파일을 읽고(1차), 그 뒤에 추적기의 지문을 읽어 나눈다
    let generated = pending_excluded_files(&mut repo).await.map_err(|fail| CommitError::plain(from_fail(fail)))?;
    let (expect_staged, expect_excluded) = split_expected(&tracked(), &generated);
    // 5. 변경 목록과 생성 파일 변경(2차: 커밋 직전의 것이다)
    let changes = pending_changes(&mut repo).await.map_err(|fail| CommitError::plain(from_fail(fail)))?;
    let spec_changed = changes.iter().any(|change| change.file == SPEC_FILE);
    let excluded_changed = pending_excluded_files(&mut repo).await.map_err(|fail| CommitError::plain(from_fail(fail)))?;
    let listed: Vec<(String, &'static str)> = changes.iter().map(|change| (change.file.clone(), change.change.as_str())).collect();
    let subject = commit_subject(input, &listed);

    // 6. 커밋. `expectStaged`·`expectExcluded`는 비어 있어도 배열로 넘긴다(비어 있으면 "아무것도 기대하지 않는다"이지 "대조하지 않는다"가 아니다)
    let request = call_input(
        &repo,
        json!({
            "message": subject,
            "body": body,
            "allowEmpty": false,
            "trailers": trailers,
            "expectStaged": pair_array(&expect_staged),
            "expectExcluded": pair_array(&expect_excluded),
            "expectedHead": expected_head,
            "hasFindSecrets": true,
            "hasOnCommitted": true,
            "hasBeforeCommit": before_commit,
        }),
    );
    let answer = run("commit", &request.to_string(), repo.hook.clone()).await;
    let value = parse_answer("commit", &answer).map_err(with_landed)?;
    if value.is_null() {
        // 남길 변경이 없다. 추적한 파일은 그대로였지만 생성 파일만 바뀐 성공한 실행도 그 내용을 마지막 체크포인트 곁에 남긴다
        let refreshed = !excluded_changed.is_empty();
        if refreshed {
            let request = call_input(&repo, json!({ "sha": input.head, "expected": pair_array(&expect_excluded) }));
            let answer = run("refreshExcludedSnapshot", &request.to_string(), repo.hook.clone()).await;
            parse_answer("refreshExcludedSnapshot", &answer).map_err(with_landed)?;
        }
        no_change_guard(landed_sha())?;
        let reload_project = excluded_changed.iter().any(|file| file == SPEC_FILE);
        return Ok(CommitOutcome::NoChange { excluded_changed, refreshed, reload_project });
    }
    let (sha, committed_sha) = read_committed(&value, landed_sha())?;
    let reload_project = spec_changed || excluded_changed.iter().any(|file| file == SPEC_FILE);
    Ok(CommitOutcome::Committed { checkpoint: value, sha, committed_sha, subject, trailers, previous_head: input.head.to_owned(), spec_changed, excluded_changed, reload_project })
}

/// `studio.yaml`의 `checkpoints.conventionalCommits`. 켜기 거름을 지난 프로젝트 값은 스키마 기본값(`true`)이 채워져 있다. **꺼 있음(`false`)일 때만** 끈다
pub fn conventional_commits(project: &JsValue) -> bool {
    !matches!(project.prop("spec").and_then(|spec| spec.prop("checkpoints")).and_then(|checkpoints| checkpoints.prop("conventionalCommits")), Some(JsValue::Bool(false)))
}

/// 스냅샷의 마지막 체크포인트와 Git 기억을 **같은 표 잠금 안에서** 함께 읽는다(결정 D3). 저장 본체가 둘을 같은 잠금 안에서 함께 바꾸므로 한쪽만 새것인 순간을 읽지 않는다
pub fn read_heads(boot: &Arc<LiveBoot>, shared: &Shared, id: &str) -> Result<(String, Option<super::create_reads::GitMemory>), CommitError> {
    let table = locked(shared);
    let head = table
        .get(id)
        .map(|entry| last_checkpoint_sha(entry.snapshot()))
        .ok_or_else(|| CommitError::other(OtherFailure::Checkpoint("세션이 표에 없습니다".to_owned())))?
        .map_err(|reason| CommitError::other(OtherFailure::Checkpoint(reason)))?
        .ok_or_else(|| CommitError::other(OtherFailure::Checkpoint("세션 스냅샷에 체크포인트가 없습니다".to_owned())))?;
    Ok((head, boot.git_memory()))
}

/// 진짜 세션의 체크포인트 저장 입력을 읽어 커밋한다(`saveCheckpoint`의 앞부분). 체크포인트 저장소(`boot.checked_repo()`: 작업 복사본, 내 폴더 방식은 세션 폴더의 `.git`과 사용자 폴더)·a1의 훅 세트를 쓰고,
/// `expectedHead`는 `LiveBoot::git_memory()`, `head`는 세션 스냅샷의 마지막 체크포인트, 제목 규칙은 세션의 프로젝트 값에서 읽는다.
/// `tracked`는 게이트가 본 지문이다(추적기의 `tracked()`)
pub async fn commit_session_checkpoint(
    boot: &Arc<LiveBoot>,
    shared: &Shared,
    id: &str,
    request: &str,
    request_is_answer: bool,
    facts: &CommitFacts,
    tracked: &(dyn Fn() -> BTreeMap<String, String> + Sync),
    on_committed: Option<OnCommitted>,
) -> Result<CommitOutcome, CommitError> {
    let (snapshot_head, memory) = read_heads(boot, shared, id)?;
    // 내 폴더 방식: 사용자 폴더 자리가 만들 때의 폴더가 아니면 git을 부르지 않는다(링크 너머 폴더를 작업 트리로 읽어 커밋하지 않는다, #1883). 체크포인트는 남지 않는다
    let repo = boot.checked_repo().map_err(|reason| CommitError::other(OtherFailure::Checkpoint(reason)))?;
    let input = CommitInput {
        request,
        request_is_answer,
        conventional_commits: conventional_commits(&boot.project()),
        facts,
        expected_head: memory.as_ref().map(|memory| memory.last_checkpoint.as_str()),
        head: &snapshot_head,
    };
    let engine = boot.clone();
    // 훅의 `findSecrets`는 그 시점의 선언이 없음을 확인한 뒤에만 "없음"으로 답한다(#1879). 커밋이 놓일 부모(`expectedHead`)와 같은 체크포인트의 선언을 본다
    let refused = Arc::new(AtomicBool::new(false));
    let check: SecretsCheck = {
        let effects = Arc::new(EngineRevertEffects::new(boot.clone(), shared.clone(), id));
        let sha = input.expected_head.map(str::to_owned);
        let refused = refused.clone();
        Arc::new(move || {
            let (effects, sha, refused) = (effects.clone(), sha.clone(), refused.clone());
            Box::pin(async move {
                let confirmed = effects.check_secrets_now(sha.as_deref()).await.is_ok();
                refused.store(!confirmed, Ordering::SeqCst);
                confirmed
            })
        })
    };
    // 선언을 읽기 전에 작업 복사본 studio.yaml의 지문을 잡고, 커밋 직전(`beforeCommit`)에 같은 지문인지 다시 본다(#1879). 찾기를 만든 뒤 선언이 바뀌면 커밋하지 않는다.
    // 지문을 잡지 못하면(프로젝트 폴더를 알 수 없음) 선언을 확인하지 못한 것과 같다
    let (spec_print, spec_stamp) = EngineRevertEffects::new(boot.clone(), shared.clone(), id).spec_basis().await.map_err(|_| CommitError::other(OtherFailure::SecretsUnconfirmed))?;
    let outcome = commit_checkpoint_with(
        repo,
        &move |callback| with_spec_guard(with_secrets_check(engine.checkpoint_hook(Some(callback)), check.clone()), spec_print.clone(), spec_stamp.clone()),
        &input,
        tracked,
        on_committed,
        true,
    )
    .await;
    match outcome {
        // 선언 확인이 거절한 훅 오류는 그 까닭으로 돌려준다(체크포인트는 `update-ref` 앞이라 남지 않았다)
        Err(CommitError { failure: CommitFailure::Other(OtherFailure::Hook), committed_sha }) if refused.load(Ordering::SeqCst) => Err(CommitError { failure: CommitFailure::Other(OtherFailure::SecretsUnconfirmed), committed_sha }),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn failure_of(answer: &str) -> CommitFailure {
        parse_answer("commit", answer).expect_err(answer)
    }

    #[test]
    fn 답의_실패_종류를_타입으로_옮긴다() {
        assert_eq!(failure_of(r#"{"ok":false,"kind":"head_moved","expected":"a","actual":"b"}"#), CommitFailure::HeadMoved { expected: "a".into(), actual: "b".into() });
        assert_eq!(failure_of(r#"{"ok":false,"kind":"staged_mismatch","files":["x","y"]}"#), CommitFailure::StagedMismatch { files: vec!["x".into(), "y".into()] });
        assert_eq!(failure_of(r#"{"ok":false,"kind":"hook"}"#), CommitFailure::Other(OtherFailure::Hook));
        assert_eq!(failure_of(r#"{"ok":false,"kind":"conflict","conflicts":["c"]}"#), CommitFailure::Other(OtherFailure::Conflict(vec!["c".into()])));
        assert_eq!(failure_of(r#"{"ok":false,"kind":"checkpoint","message":"m"}"#), CommitFailure::Other(OtherFailure::Checkpoint("m".into())));
        assert_eq!(failure_of(r#"{"ok":false,"kind":"io","message":"m"}"#), CommitFailure::Other(OtherFailure::Io("m".into())));
    }

    #[test]
    fn 모양이_빠진_실패도_같은_갈래의_실패이고_성공이_되지_않는다() {
        // head_moved·staged_mismatch는 값이 빠져도 그 갈래다(성공으로도, 다른 갈래로도 읽지 않는다)
        assert_eq!(failure_of(r#"{"ok":false,"kind":"head_moved"}"#), CommitFailure::HeadMoved { expected: String::new(), actual: String::new() });
        assert_eq!(failure_of(r#"{"ok":false,"kind":"staged_mismatch"}"#), CommitFailure::StagedMismatch { files: vec![] });
        assert_eq!(failure_of(r#"{"ok":false,"kind":"staged_mismatch","files":"x"}"#), CommitFailure::StagedMismatch { files: vec![] });
    }

    #[test]
    fn 알아보지_못한_답은_모두_실패다() {
        for answer in ["", "not json", "[]", "{}", r#"{"ok":"yes"}"#, r#"{"ok":1}"#, r#"{"ok":true}"#, r#"{"ok":false}"#, r#"{"ok":false,"kind":"new_kind"}"#, r#"{"ok":false,"kind":7}"#, r#"{"kind":"head_moved"}"#] {
            assert!(matches!(failure_of(answer), CommitFailure::Other(OtherFailure::Unreadable(_))), "{answer}");
        }
    }

    #[test]
    fn 성공의_값은_ok_true일_때만_읽는다() {
        assert_eq!(parse_answer("commit", r#"{"ok":true,"value":null}"#).unwrap(), Value::Null);
        assert_eq!(parse_answer("commit", r#"{"ok":true,"value":{"sha":"x"}}"#).unwrap()["sha"], "x");
    }

    #[test]
    fn 커밋_성공은_체크포인트의_sha와_커밋_알림이_같을_때만_읽는다() {
        let ok = read_committed(&json!({"sha": SHA}), Some(SHA.to_owned())).unwrap();
        assert_eq!(ok, (SHA.to_owned(), SHA.to_owned()));
        // 모양이 틀린 sha는 알림과 글자까지 같아도 알아보지 못한 것이다
        for odd in ["abc", &SHA.to_uppercase(), ""] {
            assert!(read_committed(&json!({"sha": odd}), Some(odd.to_owned())).is_err(), "{odd}");
        }
        // 알림이 없다: 알아보지 못했다
        assert_eq!(read_committed(&json!({"sha": SHA}), None).unwrap_err().committed_sha, None);
        // 체크포인트에 sha가 없거나 모양이 틀리다: 알려 준 sha는 남긴다
        for value in [json!({}), json!({"sha": 7}), json!({"sha": "abc"}), json!({"sha": SHA.to_uppercase()}), json!(null), json!([])] {
            let error = read_committed(&value, Some(SHA.to_owned())).unwrap_err();
            assert!(matches!(error.failure, CommitFailure::Other(OtherFailure::Unreadable(_))), "{value}");
            assert_eq!(error.committed_sha.as_deref(), Some(SHA), "{value}");
        }
        // 둘이 다르다
        let error = read_committed(&json!({"sha": SHA}), Some(OTHER.to_owned())).unwrap_err();
        assert!(matches!(error.failure, CommitFailure::Other(OtherFailure::Unreadable(_))));
        assert_eq!(error.committed_sha.as_deref(), Some(OTHER));
    }

    #[test]
    fn 변경이_없다는_답에_커밋_알림이_있으면_통과가_아니다() {
        assert!(no_change_guard(None).is_ok());
        let error = no_change_guard(Some(SHA.to_owned())).unwrap_err();
        assert!(matches!(error.failure, CommitFailure::Other(OtherFailure::Unreadable(_))));
        assert_eq!(error.committed_sha.as_deref(), Some(SHA));
    }

    #[test]
    fn 계약_차이가_있는_보고서는_영향_범위_트레일러가_붙는다() {
        let report = r#"{"ok":true,"contracts":[{"service":"api","changes":[{"kind":"schema-added","target":"User","breaking":false}]}]}"#;
        let facts = CommitFacts { report_json: Some(report.into()), checks_json: "[]".into(), passed_stages: vec!["run".into()], ..CommitFacts::default() };
        let (_, trailers) = checkpoint_texts(&facts).unwrap();
        assert_eq!(trailers.len(), 2, "{trailers:?}");
        assert!(trailers[1].starts_with("Workflow-Impact: {"), "{trailers:?}");
        // 보고서를 글로 만들 수 없었으면 영향 범위를 읽지 않는다(Node의 `reportJsonOf`가 null을 돌려준다)
        let (_, trailers) = checkpoint_texts(&CommitFacts { report_unserializable: true, ..facts }).unwrap();
        assert_eq!(trailers, vec!["Workflow-Passed: run".to_owned()]);
    }

    #[test]
    fn 본문과_트레일러는_게이트_통과_기록을_늘_남긴다() {
        let facts = CommitFacts { checks_json: "[]".into(), summary: "요약".into(), passed_stages: vec!["implement".into()], ..CommitFacts::default() };
        let (body, trailers) = checkpoint_texts(&facts).unwrap();
        assert_eq!(body, "에이전트 요약:\n요약");
        assert_eq!(trailers, vec!["Workflow-Passed: implement".to_owned()]);
        let (_, trailers) = checkpoint_texts(&CommitFacts { passed_stages: vec![], ..facts.clone() }).unwrap();
        assert_eq!(trailers, vec!["Workflow-Passed: none".to_owned()], "단계가 없어도 트레일러를 뺀 것이 아니라 `none`으로 적는다(코드 변경이면 커밋의 마지막 방어선이 막는다)");
        // 체크 목록의 모양이 틀리면 만들지 못한다(빈 본문으로 접지 않는다)
        assert!(checkpoint_texts(&CommitFacts { checks_json: "{}".into(), ..facts }).is_err());
    }
}
