//! 읽기 엔진 모델(ADR-254, #1508): 저장된 세션을 읽어 목록·스냅샷·되감기 열을 만든다.
//!
//! Node(TS)의 세션 엔진을 Rust 서버로 옮기는 일(#1300)의 첫 조각이다(읽기). 뒤 조각이 만들기·바꾸기·종료 정리를 더했고, 세션 만들기의 성공 길은 `create_run`이 잇는다(ADR-263).
//! 같은 세션 폴더에서 Node(`listSessions`·`getSnapshot`·`subscribe`)와 같은 답을 내는지는 벡터(`tests/engine_read_vectors.rs`)가 키를 정렬한 글자의 바이트까지 견준다.
//!
//! 구성
//! - `table`: 세션 표(살아 있는 세션과 보관 세션)
//! - `recover`: 저장 폴더를 읽어 표를 채우는 복구의 순수 부분. 샌드박스·터미널 치우기는 하지 않고 "치울 것 목록"으로 돌려준다
//! - `cleanup`: 그 "치울 것"을 Node와 같은 순서·조건으로 실행한다(샌드박스 → 터미널 찌꺼기, 성공했을 때만 저장 파일 다시 쓰기, ADR-256)
//! - `read`: 목록·스냅샷·되감기 열
//! - `snapshot`: 스냅샷을 JSON 값으로 들고 엔진이 읽는 필드를 보기로 꺼낸다. 보관 스냅샷(`archivedSnapshot`)
//! - `mutate`·`trust`: 보관 세션 이름 바꾸기·멈추기·지우기와 claude 신뢰 기록 확인(ADR-257)
//! - `trust_write`: 세션 폴더를 claude 폴더 신뢰에 적고 이 호출이 적은 것만 거두는 모듈. `create_run`이 부른다(ADR-262·263)
//! - `create`·`projects`: 세션 만들기(`POST /api/sessions`)의 거절 갈래와 프로젝트 찾기. 만들기가 시작될 자리에서 501(ADR-258)
//! - `create_run`: 세션 만들기의 성공 길(좁은 대상만, 단계·되돌리기는 `jangseung_session::create::run_create`, ADR-263)
//! - `workdir`·`workdir_files`: 세션 폴더 만들기와 작업 복사본 준비, 그 되돌리기. `create_run`이 부른다(ADR-259·263)
//! - `create_reads`·`backend_ready`: 세션 만들기의 읽기만 하는 단계(모델 기본값·서비스 선택·저장소 설명·git 기억·스냅샷·저장 본문)와 `claude auth status` 확인. `create_run`이 부른다(ADR-261·263)
//! - `sandbox_boot`: 만든 샌드박스를 켜는 모듈(build → up → 준비 확인 → 프로세스 기준선 → stats). 어디에도 잇지 않았다(ADR-264)
//! - `stop_run`: 이 프로세스가 만든 살아 있는 세션 멈추기(`DELETE /api/sessions/:id`, 지우기 앞의 failed 멈추기). 수명 코어의 단계 순서대로(ADR-266)
//! - `terminal_draft`: 입력창에 쓰다 만 글의 읽기·도장 파일·지킴이(저장·되살림·남은 글). 화면 해석기를 스크롤백 0·유니코드 11로 쓴다(T7c, ADR-369)
//! - `terminal_screen`·`terminal_scrollback`: 터미널 화면 해석기(xterm 헤드리스의 일반 화면 글을 옮김)와 화면 꼬리의 가림·저장·재생·지킴이. 코어가 열 때 읽고 닫을 때 쓴다(T7b, ADR-368)
//! - `terminal_core`: 세션 터미널 상태기계(재생 버퍼·구독자·열기의 동시성·세대·정리). 백엔드는 trait이라 어디에도 잇지 않았다(ADR-273)
//! - `watch_run`: 켠 세션의 ready 뒤 감시(서비스 로그 따라가기·5초 사용량·샌드박스 연결 상태). 멈추기·지우기·종료가 끊는다(ADR-272)
//! - `terminal_gateway`: 세션마다 훅 서버·도구 서버를 띄우고 닫는 모듈과 훅 라우트·처리기 trait. 처리기가 없거나 실패하면 막는다. 어디에도 잇지 않았다(ADR-275)
//! - `terminal_host`·`terminal_watch`: 이 컴퓨터 방식 터미널 백엔드의 준비(ADR-274)와 감시(관문 파일 검사·복구, 훅 없이 뜬 CLI 찾기, ADR-277). 어디에도 잇지 않았다
//! - `terminal_route`: 세션 터미널 라우트(`GET /api/sessions/:id/terminal`·`GET /api/terminals/stream`·`POST /api/sessions/:id/terminal`). 거절 갈래·구독·입력·크기·닫기를 잇고 열기의 성공 길은 501(ADR-278)
//! - `terminal_run`: 터미널 실행 상태(`ActiveRun`·`TerminalRunState`)와 실행 열기(`beginTerminalRun`)의 단계 순서·점유. 효과는 trait이다. 어디에도 잇지 않았다(ADR-281)
//! - `terminal_hooks`: 관문의 훅 처리기 중 판정과 무관한 것(안내 글·CLI 떴다 표시·대화 id 기억·CLI 끝). 어디에도 잇지 않았다(열기를 켜는 조각이 `EngineApp::terminal_handlers`로 만든다, ADR-279)
//! - `terminal_tools`: 관문 도구 서버의 도구 목록(`gatewayToolSpecs`)과 호출 거절. 안내 글의 도구 이름도 같은 목록에서 나온다. 도구는 아직 실행하지 않는다. 어디에도 잇지 않았다(H7b-1, ADR-291)
//! - `terminal_restart_tool`: 도구 `restart_service`의 본체(바뀐 파일 동기화 → 다시 만들기 → 준비 확인 → 프로세스 기준선). 어디에도 잇지 않았다(H7b-6, ADR-296)
//! - `terminal_service_tool`: 도구 `run_in_service`의 본체(`docker compose exec -T`, 출력 조립·자르기, 시간·상한·취소). 어디에도 잇지 않았다(H7b-3, ADR-293)
//! - `terminal_http_tool`: 도구 `http_request`의 본체(edge 포트로만 보내기·응답 본문 1MiB 상한·가림→벗기기→가림→자르기). 어디에도 잇지 않았다(H7b-5, ADR-295)
//! - `terminal_tool`: 도구 호출의 판정 순서와 공통 처리(`runTerminalTool`·`executeTool`: 정책·입력 검사·결과 반복 대체·줄·이벤트). 본체는 모두 거절한다. 어디에도 잇지 않았다(H7b-2, ADR-292)
//! - `terminal_pretool`: 쓰기 직전(PreToolUse) 처리기의 판정과 사실 읽기(`terminalToolDecision`). 처리기(`TerminalHooks::pre_tool`)가 부른다. 어디에도 잇지 않았다(H5, ADR-288)
//! - `session_infra`: 준비된 세션의 컨테이너가 모두 running인지 읽기만 하는 확인(자동 복구 없음, 사용자 결정). 어디에도 잇지 않았다(H4c, ADR-285)
//! - `session_effects`·`checkpoint_hooks`: 엔진 어디서나 부르는 `notice` 이벤트·저장 예약 도우미와, 체크포인트 저장소의 훅 세트(백업 id 순번·시크릿 훅·`onCommitted`). 훅 세트는 어디에도 잇지 않았다(H6a-1, ADR-297)
//! - `checkpoint_commit`: 체크포인트 저장의 커밋 입력 조립과 호출(`saveCheckpoint`의 앞부분: 기대 지문 나누기·제목·본문·트레일러·`expectedHead`·시크릿 검사·오류 종류 매핑·커밋이 없을 때의 생성 파일 스냅샷). 어디에도 잇지 않았다(H6d-2a, ADR-322)
//! - `checkpoint_save`: 체크포인트 저장의 커밋 뒤 순서(목록·게이트 기록·Git 기억·이벤트를 한 잠금에서, 변경 크기·무시된 파일 알림·F3)와 실패 갈래(`decide_save_failure`·되붙이기·`landed_checkpoint`·저장 뒤 위반 판정). 어디에도 잇지 않았다(H6d-2b, ADR-324)
//! - `revert_restart`: 되돌린 뒤 서비스 다시 띄우기(`restartServicesFor`의 훅 연산)와 `reverted` 이벤트. 어디에도 잇지 않았다(H6a-3, ADR-299)
//! - `close_text`·`model_observation`: 터미널 실행을 닫을 때의 글(되돌린 결과·멈춘 이유·알림)과 `run_finished` 이벤트·모델 이름 다듬기, 모델 관측 파일 기록. 어디에도 잇지 않았다(H6a-4a, ADR-300)
//! - `close_run`: 터미널 실행 닫기의 조립(`abandonTerminalRun`·`settleTerminalRun`·`finishTerminalClose`·`detachTerminalRun`·`announceTerminalRun`). 되돌리기·끝 글·관측 기록을 코어가 정한 순서로 잇는다. 어디에도 잇지 않았다(H6a-4b, ADR-301)
//! - `gate_sandbox`: `gate_effects`의 샌드박스 효과(서비스 안 명령·다시 띄우기·자원·로그·주소·HTTP)의 본체. 어디에도 잇지 않았다(H6e-2b, ADR-331)
//! - `gate_effects`: 게이트 호스트에 꽂을 진짜 `GateEffects`의 읽기 효과(`emit`·`redact`·`test_changes`·`baseline_snapshot`·`find_secrets`·자동 읽기 셋). 나머지는 `missing` 그대로. 어디에도 잇지 않았다(H6e-2a, ADR-328)
//! - `turn_front`: 터미널 턴 끝 본체의 앞쪽(감시 확인·1단계 nothing·위반·Git 맞추기·지문·읽기만·2단계 바뀐 것 없음·답 글·턴 상한·`checking`). 게이트로 넘기거나 닫는다. 어디에도 잇지 않았다(H6e-5a, ADR-332)
//! - `turn_save`: 터미널 턴 끝의 통과 뒤 저장(`Saving` 단계로 넘기기·커밋 사실 조립·`save_checkpoint`·`Moved` 재시도·통과로 닫기)과 `catch`의 남은 체크포인트(`landed`). 실행을 통과로 닫는 유일한 자리다. 어디에도 잇지 않았다(H6e-5b-2, ADR-335)
//! - `turn_gate`: 터미널 턴 끝 본체의 게이트 단계(검증 준비·`gate_reached`·게이트 반복·재시도·소진·`catch`의 기본 갈래). 통과는 저장 단계(e-5b-2)에 넘기고 이 조각은 실행을 통과로 닫지 않는다. 어디에도 잇지 않았다(H6e-5b-1, ADR-334)
//! - `cancel_run`: 실행 취소 라우트(`POST /api/sessions/:id/runs/:runId/cancel`). 권한·세션·코어 판정을 잇고 취소 신호·CLI에 Esc·닫기 태스크(되돌리기)를 띄운다(ADR-344)
//! - `resume_run`: 다시 켜기 라우트(`POST /api/sessions/:id/resume`). 권한·레지스트리 코어의 이어받기 판정·폴더 확인을 잇고, 남은 변경을 보관본과 함께 버린 뒤 새 샌드박스로 같은 id의 새 세션을 바꿔 끼우고 켠다(`resumed`, ADR-347)
//! - `json_out`: `JSON.stringify`와 같은 글자, 키를 정렬한 비교용 글자

pub mod backend_ready;
pub mod backend_rules;
pub mod boot_run;
pub mod cancel_run;
pub mod change_size_run;
pub mod changes_run;
pub mod checkpoint_commit;
pub mod checkpoint_save;
pub mod checkpoint_hooks;
pub mod checkpoint_state;
pub mod close_revert;
pub mod close_run;
pub mod close_text;
pub mod check_changes;
pub mod cleanup;
pub mod create;
pub mod create_reads;
pub mod create_run;
pub mod file_watch;
pub mod first_request;
pub mod issue_sync_skip;
pub mod gate_browser;
pub mod gate_effects;
pub mod gate_load;
pub mod gate_sandbox;
pub mod json_out;
pub mod local_edits;
pub mod local_folder_pin;
pub mod local_relay;
pub mod local_token;
pub mod merge_preview_run;
pub mod model_observation;
pub mod mutate;
pub mod projects;
pub mod read;
pub mod recover;
pub mod resume_run;
pub mod revert_restart;
pub mod sandbox_assets;
pub mod sandbox_boot;
pub mod sandbox_create;
pub mod serve;
pub mod session_effects;
pub mod session_infra;
pub mod shutdown;
pub mod snapshot;
pub mod stop_run;
pub mod table;
pub mod terminal_core;
pub mod terminal_draft;
pub mod gate_repeat_note;
pub mod agents_overview;
pub mod agents_pending;
pub mod agents_route;
pub mod agents_pulse;
pub mod terminal_activity;
pub mod terminal_screen;
pub mod state_file;
pub mod terminal_scrollback;
pub mod terminal_agents;
pub mod terminal_hooks;
pub mod terminal_host;
pub mod terminal_open;
pub mod terminal_gateway;
pub mod terminal_pretool;
pub mod terminal_prompt;
pub mod terminal_route;
pub mod terminal_telemetry;
pub mod terminal_http_tool;
pub mod terminal_restart_tool;
pub mod terminal_service_tool;
pub mod terminal_tool;
pub mod terminal_tools;
pub mod terminal_run;
pub mod terminal_verification;
pub mod terminal_watch;
pub mod test_reports_run;
pub mod trust;
pub mod trust_write;
pub mod turn_front;
pub mod turn_gate;
pub mod turn_save;
pub mod turn_signals;
pub mod turn_tasks;
pub mod violation_run;
pub mod watch_run;
pub mod workdir;
pub mod workdir_files;

pub use read::{to_json, ListQuery, ReadError, ReplayError};
pub use recover::{Cleanup, RecoverEnv, Recovery, SkipReason};
pub use snapshot::{archived_snapshot, session_backend, SnapshotView};
pub use table::{Engine, Entry};
