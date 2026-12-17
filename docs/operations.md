# 운영

이 문서는 jangseung을 개인 개발 환경이 아닌 공유 서버에서 운영할 때 확인해야 할 항목을 정리합니다.

## 실행 모드

| `JANGSEUNG_MODE` | 용도 | 주의 사항 |
|---|---|---|
| `demo` | 모델 없이 제품 흐름 시연 | 실제 코드 작업용이 아님 |
| `claude-code` | 개인 PC의 Claude Code 로그인 사용 | 공유 서버에서 사용하지 않음 |
| `codex` | 개인 PC의 Codex CLI(ChatGPT 로그인) 사용 | 공유 서버에서 사용하지 않음 |
| `commandcode` | 개인 PC의 Command Code 로그인 사용(모델 선택, 무료 모델) | 공유 서버에서 사용하지 않음 |
| `opencode` | 개인 PC에 설치된 OpenCode CLI 사용(모델 선택, 기본 무료 모델) | 공유 서버에서 사용하지 않음 |
| API 모드 | 모델 레지스트리와 API 자격 증명 사용 | 공유 환경 권장 |

모드는 `pnpm studio launch --mode local|commandcode|codex`(또는 명령 없는 `pnpm studio --mode …`)로 고르는 것이 기본 길입니다. 이 길은 Rust 앞단(`crates/jangseung-server`)이 공개 포트를 열고 Node 서버를 그 자식으로 띄웁니다(ADR-195). 아래의 `pnpm studio:codex`·`studio:commandcode`·`studio:opencode`·`studio:local`은 앞단과 desk 없이 Node 서버만 `JANGSEUNG_MODE`를 줘서 직접 띄우는 개발용 길입니다. `launch.ts`의 설명대로 앞단 없이 뜬 서버는 인증 판단을 하는 앞단이 없는 다른 서버이므로 공유 환경에는 쓰지 않습니다(두 길의 인증 동작 차이를 이 문서를 쓰며 따로 재지는 않았습니다). `opencode`는 `launch --mode`에 없어서 `pnpm studio:opencode`가 유일한 길입니다.

프로젝트, 세션, Fleet 데이터는 각각 `JANGSEUNG_PROJECTS_DIR`, `JANGSEUNG_SESSIONS_DIR`, `JANGSEUNG_FLEETS_DIR`로 위치를 분리할 수 있습니다. 운영에서는 영속 볼륨에 두고 접근 권한을 제한하세요.

`claude-code` 모드에서 쓸 모델은 `JANGSEUNG_CLAUDE_CODE_MODEL`로 고정할 수 있습니다(예: `sonnet`). 비우면 로그인 계정의 기본 모델을 씁니다. 실제로 쓴 모델 이름은 세션 이벤트로 기록됩니다.

### 세션별 백엔드 (`JANGSEUNG_BACKENDS`)

`JANGSEUNG_MODE`는 **기본값**입니다. 아무것도 설정하지 않으면 지금과 한 글자도 다르지 않습니다. `JANGSEUNG_BACKENDS`에 쉼표로 백엔드를 적으면 세션을 만들 때 그중 하나를 고를 수 있습니다(예 `claude-code,codex,commandcode,opencode`). 비우면 서버 모드 하나뿐이고, **목록 밖 백엔드를 요청하면 거부**합니다(HTTP 400). `demo` 서버에서는 백엔드 선택을 끕니다.

- 서버 모드(`JANGSEUNG_MODE`)는 언제나 쓸 수 있습니다(계획 기본·통합 세션의 백엔드).
- desk의 새 요청(`Ctrl-b n`)이 규칙표로 고르는 AI도 이 목록 안에서만 고릅니다(`route: 'rules'`, 이번만 다른 AI는 `route: 'direct'`, [시작하기](getting-started.md#규칙으로-ai-골라-보내기)). 규칙표는 `JANGSEUNG_BACKEND_RULES_FILE`(기본 `~/.cache/jangseung/backend-rules.json`)에 둡니다. 파일을 쓸 수 없으면(깨진 JSON·형식 오류·허용 목록 밖 AI·읽기 오류) 규칙으로 보내는 요청은 409로 거절하고, 파일을 고치면 다시 시작하지 않아도 다시 읽습니다.
- 세션을 만들 때 `POST /api/sessions`의 `backend`로 고릅니다. `commandcode`·`opencode` 백엔드일 때는 `modelId`가 그 CLI의 모델 id입니다(서버 모드가 아니라 이 세션의 백엔드를 봅니다).
- **CLI 백엔드는 세션을 만들기 전에 기존 로그인 사전 확인을 합니다.** 실패하면 샌드박스를 띄우지 않고 이유를 돌려줍니다(요청마다 러너도 한 번 더 확인합니다).
- 작업 분해(고정 계획, 서버 안에서만)의 레인마다 backend·model을 실을 수 있습니다. 한 레인의 작업은 같은 backend·model이어야 합니다(레인은 한 세션). 모델이 만든 계획(API 모드)은 backend를 쓰지 않습니다.
- **한계:** 백엔드마다 토큰·캐시를 세는 방식이 다릅니다(로컬 CLI 구독은 청구가 없고, API는 단가가 다릅니다). 백엔드를 섞은 실행을 비교할 때는 합계가 아니라 **모델별 사용량**(세션 이벤트·토큰 탭)으로 보세요.

### 모델 설정과 CLI 러너

- `JANGSEUNG_REVIEW_MODEL` — AI 리뷰를 맡는 모델. claude-code 모드는 Claude Code에 넘기는 모델 이름(예: `opus`), API 모드는 모델 레지스트리 id입니다. studio.yaml의 `models.review`가 먼저이고, 리뷰를 돌릴 때 따로 고른 리뷰어가 그보다 먼저입니다. 없으면 지금과 같습니다.
- 실패 시 모델 승격과 계획-실행 분리(`JANGSEUNG_PLAN_MODEL`·`JANGSEUNG_EXECUTE_MODEL`·`JANGSEUNG_PLAN_BRIEF`, studio.yaml의 `models.plan`·`models.execute`)는 채팅 경로와 함께 지웠습니다. 환경 변수와 `models.plan`·`models.execute`는 이제 아무 효과가 없습니다([ADR-060](decisions.md#adr-060-모델-승격은-게이트의-실패-서명으로-정한다)·[ADR-075](decisions.md#adr-075-계획은-큰-모델로-한-번-세우고-실행은-작은-모델로-한다) 상단의 "지금 상태").

> **실제 계정 확인 범위**: 2026-10-28에 실제 ChatGPT 구독으로 러너를 직접 실행 5번·러너 6번 돌려 [#54](https://github.com/dj258255/jangseung/issues/54)의 항목(토큰이 턴별인지 누적인지, 캐시 포함 여부, 노출 도구 목록, 격리된 설정에서 로그인 유지, 사용 한도 오류 모양)을 확인했고, E1을 Codex로 24회 재현했습니다([실측](experiments.md#2026-10-28-codex-실측), [E1-b](experiments.md#2026-10-28-e1-b-codex-재현)). 계정 기본 모델 하나와 SDK 0.157.0으로만 봤고 첫 실측은 가짜 샌드박스였습니다. 다른 모델, API 키 경로, 한도에 닿지 않는 긴 사용은 확인하지 않았습니다.

`codex` 모드는 `pnpm studio launch --mode codex`(`JANGSEUNG_MODE=codex`)로 켭니다. 쓸 모델은 `JANGSEUNG_CODEX_MODEL`로 고정하고, 비우면 로그인 계정의 기본 모델을 씁니다. Codex SDK에는 대화를 갈라 이어받는 경로가 없어 **이전 대화를 이어받지 않습니다**. 대신 세션에 최근 3개 요청의 요약(요청 앞 200자·결과 앞 300자, 블록 전체 2,000자 상한)만 남겨 다음 요청 앞에 붙입니다. 격리는 세 겹입니다: 실행마다 만드는 빈 작업 폴더 + 읽기 전용 샌드박스 + 빈 `CODEX_HOME`(로그인 파일 `auth.json`만 심볼릭 링크로 빌려오고 사용자 `~/.codex`의 설정·스킬·MCP 서버는 읽지 않음). 다른 사람이 쓰는 서버가 아니라 **본인 PC 전용**입니다.

`commandcode` 모드는 `pnpm studio launch --mode commandcode`(`JANGSEUNG_MODE=commandcode`)로 켭니다. 모델은 세션을 만들 때(`POST /api/sessions`의 `modelId`, desk 새 요청의 AI·계정 선택) 고르거나 `JANGSEUNG_CMD_MODEL`로 고정하고, 비우면 로그인 계정의 기본 모델(보통 DeepSeek)을 씁니다. `JANGSEUNG_CMD_FREE_ONLY=1`이면 무료 모델만 쓰도록 강제합니다(고른 모델이 무료가 아니면 세션을 만들지 않습니다). 실제로 쓴 모델 이름은 세션 이벤트로 기록됩니다. 격리는 실행마다 만드는 빈 작업 폴더 + 프로젝트 `.commandcode/settings.json`의 `permissions.allow: ["mcp__b_studio__*"]`(그 밖의 내장 도구는 헤드리스 기본에서 거부) + 빈 임시 HOME(로그인 파일 `~/.commandcode/auth.json`만 심볼릭 링크로 빌려오고 사용자 설정·스킬·mods·MCP 서버는 읽지 않음) 세 겹입니다. Command Code는 대화를 갈라(fork) 이어받으므로 이전 대화를 이어서 작업할 수 있습니다. 다른 사람이 쓰는 서버가 아니라 **본인 PC 전용**입니다.

`opencode` 모드는 `pnpm studio:opencode`(`JANGSEUNG_MODE=opencode`)로 켭니다. **모델을 반드시 골라야 합니다**(CLI·벤치·스튜디오 모두 기본 모델을 추측하지 않습니다). 로그인한 제공자의 모델을 고르고, 로그인 파일(`~/.local/share/opencode/auth.json`)이 있으면 실행마다 임시 HOME에 심볼릭 링크로만 빌려옵니다(내용을 읽거나 복사하지 않습니다). `JANGSEUNG_OPENCODE_FREE_ONLY=1`이면 무료 모델만 보여줍니다(기본은 꺼짐). 실제로 쓴 모델 이름은 세션 이벤트로 기록됩니다.

**무료 Zen 거절(중요).** 무료 Zen 티어(`opencode` 제공자의 free 모델)는 jangseung처럼 내장 도구를 좁힌 구성을 거절합니다. 조건을 나눠 잰 결과입니다(무료 모델, 요청 "reply with the single word ok").

| 조건 | 결과 |
|---|---|
| 격리 HOME·XDG, 설정 없음, 기본 에이전트 | 성공 |
| 전용 에이전트 `b-studio`(`*: deny`, `read: allow`), MCP 없음 | 403 `OpenCode's free tier can only be used from within OpenCode` |
| 내장 `build` 에이전트 권한만 덮어씀(`*: deny`, `read: allow`), MCP 없음 | 같은 403 |

원인은 격리 HOME도 MCP도 아니라 **내장 도구 구성을 좁힌 것**입니다. jangseung 경계("모델은 jangseung 도구만")를 풀어 이 검사를 통과시키지 않습니다 — 보안 후퇴이고 제공자 정책 우회입니다. 대신 무료 Zen 모델을 `usable: false`로 표시해 고를 수 없게 하고, 러너는 이 오류를 `provider_gate`로 분류해 재시도하지 않고 한 번만 알립니다(게이트 재시도·fork 포함). 그 오류 뒤 `opencode run`이 멈출 수 있어, 러너는 오류 이벤트를 받으면 자식을 죽이고 제한 시간 안에 실패로 끝냅니다. 쓸 수 있는 모델이 하나도 없으면 화면이 `opencode auth login` 안내를 보여줍니다.

격리는 세 겹입니다: 실행마다 만드는 빈 작업 폴더 + 그 폴더의 `opencode.json`에 정의한 전용 에이전트 `b-studio`(`permission`에서 넓은 `*: deny`를 먼저, 좁은 `b_studio_*: allow`를 나중에 둡니다 — opencode는 마지막으로 맞는 규칙이 이기고, 허용 키는 MCP 도구 이름 글롭입니다) + 빈 임시 HOME(XDG 경로까지 임시 HOME 아래로 돌리고, `OPENCODE_CONFIG`로 실행별 설정만 싣고 `OPENCODE_DISABLE_PROJECT_CONFIG`로 상위 폴더 설정을 막습니다). OpenCode는 대화를 갈라(fork) 이어받으므로 이전 대화를 이어서 작업할 수 있습니다. 다른 사람이 쓰는 서버가 아니라 **본인 PC 전용**입니다.

## API 인증

웹 화면이 없으므로 이 절의 인증은 스튜디오 서버 API의 인증입니다. 공개 포트를 여는 Rust 앞단이 인증 판단(`decideRequest`와 같은 규칙)을 먼저 하고 거절만 직접 응답하며, 통과한 요청은 바꾸지 않고 Node 서버로 넘깁니다. Node 서버도 같은 판단을 한 번 더 합니다(ADR-195 4c).

### 인증 없는 모드 (기본, 개인 PC)

`JANGSEUNG_AUTH`를 정하지 않으면 인증 없이 동작합니다. 이 모드에서는 **이 컴퓨터의 주소(`127.0.0.1`·`localhost`·`::1`)로 온 요청만** 받습니다. 요청을 보낸 쪽을 가릴 수단이 Host뿐이라서입니다 — 다른 사이트가 자기 도메인을 127.0.0.1로 풀리게 하면(DNS 리바인딩) 브라우저는 그 도메인으로 로컬 스튜디오를 부를 수 있습니다.

**Host만으로는 부족합니다.** 같은 컴퓨터의 컨테이너(`host.docker.internal`은 호스트 루프백으로 이어집니다)나 다른 프로세스는 Host를 마음대로 정할 수 있어서, 인증 없는 모드는 상태 확인(`/api/health`·`/api/health/routes`, 정확히 일치) 말고는 **모든 요청에 로컬 토큰 쿠키**(`b_studio_local`)를 요구합니다. 토큰은 서버가 시작할 때 `~/.cache/jangseung/launch/local-token`(폴더 0700·파일 0600)에 만들고, desk와 `studio` 명령이 그 파일을 읽어 모든 요청에 싣습니다. 직접 `curl`로 부르려면 `Cookie: b_studio_local=<파일의 값>`을 더하세요(ADR-252).

인증 없이 다른 이름으로 띄워야 하면(사설망 안의 호스트 이름, 앞단 프록시) 그 이름을 적습니다. 적은 이름으로 닿을 수 있는 사람은 모두 믿는다는 뜻이므로, 여러 사람이 쓰는 서버에서는 아래의 token·proxy 모드를 쓰세요.

```bash
JANGSEUNG_ALLOWED_HOSTS=studio.internal,build-box pnpm studio launch
```

- 쉼표로 구분하고 포트는 적지 않습니다. 대소문자를 가리지 않습니다.
- 상태 확인(`/api/health`)은 Host와 상관없이 응답합니다.
- 세션 터미널은 이 값과 상관없이 이 컴퓨터의 주소로 연 화면에서만 됩니다.

### token 모드

```bash
pnpm studio auth token alice
```

출력된 평문 토큰은 사용자에게 한 번만 전달하고, 해시 값은 `JANGSEUNG_AUTH_TOKENS`에 넣습니다. 클라이언트는 `POST /api/auth/login`에 `{ "name": "alice", "token": "<평문 토큰>" }`을 보내 서명한 세션 쿠키(`b_studio_session`, 스크립트가 읽지 못하고 `SameSite=Lax`)를 받아 이후 요청에 싣습니다. 로그인 화면은 없습니다(웹 화면이 지워졌습니다). 로그인 라우트는 `/api/auth/login`·`logout`·`revoke`입니다. 주요 변수는 `JANGSEUNG_AUTH=token`, `JANGSEUNG_AUTH_SECRET`, `JANGSEUNG_AUTH_TOKENS`, `JANGSEUNG_AUTH_ADMINS`, `JANGSEUNG_AUTH_SESSION_HOURS`입니다.

### proxy 모드

oauth2-proxy 같은 신뢰할 수 있는 인증 프록시 뒤에 둘 때 사용합니다. `JANGSEUNG_AUTH=proxy`, `JANGSEUNG_AUTH_PROXY_SECRET`, `JANGSEUNG_AUTH_USER_HEADER`를 설정하고, 외부 요청이 jangseung에 직접 닿지 않도록 네트워크 계층에서도 프록시를 강제하세요.

## 토큰 사용량 제한

- `JANGSEUNG_SESSION_TOKEN_LIMIT`: 세션 하나의 누적 토큰 상한
- `JANGSEUNG_USER_TOKEN_LIMIT`: 사용자별 기간 상한
- `JANGSEUNG_USER_TOKEN_WINDOW`: 사용자 한도 기간
- `JANGSEUNG_USAGE_DIR`: 사용자별 사용량 기록 위치(같은 폴더의 `spend.json`에 터미널 세션이 날마다 CLI·모델별로 쓴 토큰과 CLI가 알린 비용을 35일까지 남깁니다. `studio desk` 사용량 화면의 오늘·최근 7일이 이것을 읽습니다)

상한을 넘으면 진행 중인 요청을 멈추고 검증 전 변경을 되돌립니다. 모델 공급자 청구 한도도 별도로 설정해야 합니다.

## 토큰 보기

토큰 보고서(`GET /api/projects/<id>/token-report`)는 실행(요청)마다 어디서 컨텍스트가 커졌는지 계산합니다. 세션 기록에서 계산하므로 추가 모델 호출이 없습니다. 아래 항목(턴별 컨텍스트, 도구별 비중 등)은 웹 화면의 세션 토큰 탭이 보여 주던 것이고 웹 화면은 지워졌습니다. desk 기록 화면(`Ctrl-b h`)의 토큰 탭은 프로젝트·기간별 합계와 세션별·모델별 막대를 보이며, 아래 항목을 desk가 모두 보여 주는지는 확인하지 못했습니다.

- **턴별 컨텍스트**: 실행 안의 모델 요청마다 입력 크기(input + 캐시 읽기 + 캐시 쓰기)와 직전 턴 대비 증가량입니다. 증가량이 20,000 토큰을 넘으면 경고합니다.
- **도구별 비중**: 도구 결과가 모델에 간 글자 합과 비중입니다. 가장 큰 누수원(`run_in_service`·`http_request`·`read_file`)을 찾는 데 씁니다.
- **큰 결과 상위 5**: 모델에 간 글자와 자르기 전 원래 글자를 함께 보여 줍니다. 원래 글자가 6,000자를 넘으면 경고합니다.
- **경고**: 큰 결과, 같은 결과 반복(참조로 대체됨), `node_modules` 읽기, 컨텍스트 급증을 모읍니다.
- **합계·캐시 적중률**: 캐시 적중률은 캐시 읽기 ÷ (입력 + 캐시 읽기 + 캐시 쓰기)입니다.

토큰은 **기록된 값만** 씁니다. 글자 수에서 토큰을 추정하지 않습니다(언어·토크나이저마다 달라 틀린 숫자가 되기 때문입니다). desk 작업 나누기 화면(`Ctrl-b t`)의 레인 카드에는 그 레인 작업들의 캐시 읽기·출력 합계를 한 줄로 적습니다.

추정 비용을 보려면 100만 토큰당 단가를 달러로 넣습니다. **네 값이 모두 있어야** 계산하고, 없으면 "단가 미설정"으로 둡니다.

- `JANGSEUNG_PRICE_INPUT_PER_M`
- `JANGSEUNG_PRICE_OUTPUT_PER_M`
- `JANGSEUNG_PRICE_CACHE_READ_PER_M`
- `JANGSEUNG_PRICE_CACHE_WRITE_PER_M`

한 실행에 모델이 섞이면(승격 등) 단가 하나로는 비용이 틀립니다. 모델 이름 일부를 키로 하는 단가 표를 `JANGSEUNG_TOKEN_PRICES_JSON`(JSON 문자열)에 넣으면 **모델별로 곱한 값이 단일 단가보다 우선**합니다. 키가 모델 이름에 포함되면 매칭하고, 여러 개면 가장 긴 키를 씁니다(예 `haiku-4-5`). 값을 찾지 못한 모델이 하나라도 있으면 합계 비용은 쓰지 않고 "단가 없음: <모델>"만 보여 줍니다. **값은 코드에 적지 않고 이 환경 변수로만** 받습니다.

```json
{
  "<모델 이름 일부>": { "inputPerM": …, "outputPerM": …, "cacheReadPerM": …, "cacheWritePerM": … }
}
```

JSON이 잘못됐으면 서버는 죽지 않고 토큰 보고서에 "단가 표를 읽지 못했습니다: 이유" 경고를 남기고 단가 없음으로 취급합니다.

### 도구 결과 예산

도구 결과는 실행이 끝날 때까지 컨텍스트에 남아 뒤 턴마다 캐시 읽기로 다시 계산됩니다. 그래서 결과 본문에 예산을 둡니다(결정 근거는 [ADR-055](decisions.md#adr-055-도구-결과에-예산을-두고-토큰-사용을-턴-단위로-보인다)).

| 도구 | 예산 | 자르는 방식 |
|---|---|---|
| `run_in_service` | stdout+stderr 합 6,000자 | 뒤쪽 75% 위주(테스트·빌드 실패 요약이 뒤에 있다) |
| `http_request`(HTTP 본문) | 4,000자 | HTML이면 태그를 벗긴 "보이는 글자" 기준 |
| `read_file` | 12,000자 | 앞쪽 80% 위주. 잘리면 파일이 몇 줄인지와 `read_lines`로 읽으라는 안내를 붙인다 |
| `read_lines` | 한 번에 400줄, 12,000자 | 고른 줄 범위만. 머리줄에 `[경로 A-B줄 / 전체 N줄]` |
| `search_files` | 결과 1~200건, 한 줄 200자 | 낱말(글자 그대로)이 든 줄을 `경로:줄: 내용`으로. 파일 5,000개·폴더 5,000개·64MB까지 훑고 넘으면 잘렸다고 알린다 |
| `service_logs` | 30,000자(줄 수 상한 1-400은 그대로) | 앞쪽 위주 |

한 실행 안에서 **같은 도구·같은 입력의 결과가 앞과 완전히 같으면** 본문 대신 "(앞의 N번째 호출 결과와 같습니다)"를 돌려줍니다. 쓰기 도구가 성공하면 읽기 도구(`read_file`·`read_lines`·`search_files`·`list_files`) 캐시를 비웁니다.

### 레인 사이 계약(작업 분해)

계획 모델에게 **레인 사이 인터페이스 계약**을 한 번 받아, 레인을 돌리기 전에 S2(계약 먼저)로 게시합니다. [E2](experiments.md#2026-09-29-e2-조율-전략-s2s5)에서 계약을 먼저 공유하면 격리 병렬(4/9)보다 성공이 많았지만(9/9), 그 계약은 **사람이 써 준 것**이었습니다([ADR-059](decisions.md#adr-059-계약으로-엮인-병렬-작업은-계약을-먼저-게시하고s2-조율은-켤-때만-한다)의 가장 큰 한계). 이 설정은 그 계약을 계획 모델이 쓰게 합니다.

- `JANGSEUNG_PLAN_CONTRACTS=on`이면 켭니다. **기본은 꺼짐**입니다 — 효과를 벤치로 재기 전에는 켜지 않습니다(ADR-059 보강 예정).
- 켜도 **API 모드의 모델 계획**(고정 계획 아님)에서, 레인이 **2개 이상**이고, 조율 입력이 없을 때만 받습니다. 레인이 하나면 레인 사이 경계가 없어 모델을 부르지 않습니다.
- 계약을 받지 못하면(형식 오류·모델 오류) **계획을 실패시키지 않고** 계약 없이 진행합니다. 계획 카드의 "레인 사이 계약" 절에 이유를 담은 경고 한 줄이 남고, 그때까지 쓴 토큰은 지표에 남습니다.
- 계약 호출의 토큰·시간은 계획 지표에 따로 남고(`metrics.contracts`), **합계 토큰과 모델 호출 수도 함께 늘어납니다** — 계약이 공짜처럼 보이지 않게 하려는 것입니다.
- 계약 본문·refs는 게시 전에 S3의 모델 게시와 같은 규칙으로 프로젝트 시크릿 값을 가립니다. 계약 메모는 `plan` 레인이 검증기 이름으로 게시하며(레인은 읽기만), 게시되지 못한 계약이 있으면 그 수도 화면에 표시합니다.
- 벤치는 `--contracts human|model`로 **계약의 출처만** 바꿔 같은 과제를 비교합니다([벤치 사용법](../apps/studio/bench/coordination/README.md)). 원문은 결과 폴더의 `contracts/`에 저장됩니다.

## 작업대에서 요청 보기

보낸 요청은 터미널 작업대(`studio desk`)에서 봅니다(ADR-186). 웹의 작업 화면(`/work`)은 없어졌습니다.

- 사이드바는 스페이스(프로젝트)마다 세션 수와 가장 급한 상태를, 카드 화면은 세션마다 상태·지금 하는 일·게이트 결과·토큰을 보입니다. 개입이 필요한 세션(권한·답·입력 기다림, 검증 실패, 확인 필요)은 사이드바에 `!`가 붙고 벨과 OS 알림을 냅니다. 급한 세션이 위에 오고, `Ctrl-b j`로 다음에 볼 세션에, `Ctrl-b Space`로 아무 세션에나 바로 갑니다.
- 같은 목록을 `GET /api/agents`로 받습니다. 항목마다 상태, 개입 사유(계획 승인 대기 > 검증 실패 > 확인 필요 > 세션 오류 > 토큰 한도), 토큰, 터미널의 에이전트·서브에이전트 내역(`agents`)과 할 수 있는 범위(`capabilities`)가 실립니다.
- 바뀔 때마다 받으려면 `GET /api/agents/stream`(SSE)을 엽니다. 처음에 `{"type":"full","items","totals"}`가, 그다음 바뀔 때마다 `{"type":"delta","items"(바뀐 항목),"removed"(사라진 id),"order"(전체 순서),"totals"(바뀌었을 때만)}`가 옵니다. desk는 이 통로를 먼저 쓰고, 끊기면 `GET /api/agents`를 1.5초마다 묻습니다. 한 서버에 8개까지 열고 넘으면 429로 답합니다.
- 여러 명 비교와 작업 분해는 desk의 비교 화면(`Ctrl-b f`)과 작업 나누기 화면(`Ctrl-b t`)에서 봅니다.
- 범위는 기존 목록 함수(세션 목록·`listTaskPlans`·`listFleets`)가 돌려주는 것 그대로입니다. 권한 규칙을 새로 만들지 않습니다(읽기는 로그인한 사람, 바꾸기는 만든 사람·관리자).

터미널의 CLI가 사람의 답을 기다리는 것은 `terminal.waiting`(`question`)으로 보입니다. 옛 `pendingQuestion`(에이전트의 되묻기 도구가 남기던 질문)은 도구와 함께 지웠고, 옛 기록에 있어도 읽지 않습니다.

## 모델 레지스트리

[`config/model-registry.example.json`](../config/model-registry.example.json)을 복사해 공급자, 모델, 비용과 기능을 설정하고 `JANGSEUNG_MODEL_REGISTRY`로 경로를 지정합니다. API 키는 레지스트리 파일에 넣지 말고 공급자별 환경 변수나 시크릿 저장소에서 주입하세요.

## 남은 샌드박스 자원 정리

비정상 종료나 실패로 남은 샌드박스 자원(컨테이너·이미지·볼륨·네트워크)을 확인하고 지웁니다. Docker VM 디스크가 가득 차 샌드박스가 뜨지 않을 때도 같은 명령을 씁니다.

```bash
pnpm studio sandbox prune --dry-run
pnpm studio sandbox prune
```

`--dry-run`은 지울 목록만 보여 주고 아무것도 지우지 않습니다. 기본 동작은 지울 목록을 먼저 보여 준 뒤 지웁니다.

이름이 `studio-<프로젝트>-<6자리 16진수>` 형태인 compose 자원만 대상으로 하며, 다음은 지우지 않고 건너뜁니다.

- `b-studio.cache=true` 라벨이 붙은 공유 캐시 볼륨 — 다음 세션의 기동 속도가 여기에 달려 있습니다.
- compose 라벨이 없는 익명 볼륨 — 어느 프로젝트가 만들었는지 알 수 없습니다.
- 실행 중인 샌드박스의 자원 — 다른 세션이 쓰는 중일 수 있습니다.

강제 삭제(`-f`)를 쓰지 않으므로 사용 중인 자원은 건너뜁니다. 지우지 못한 자원은 이유와 함께 출력합니다.

## 캐시 효과 재기

공유 캐시가 기동을 얼마나 빠르게 하는지는 "기동 중 받은 바이트"와 "기동 시간"으로 잽니다. 세션을 띄운 직후 스튜디오가 서비스가 준비된 시점에 `docker stats`를 한 번 읽어 컨테이너별 수신/송신 바이트를 기록합니다(컨테이너 수명 누계라 기동 직후에는 "기동 중 받은 양"입니다). 값은 다음에서 봅니다.

- 리소스: 서비스별 **받음 / 보냄** 값(웹 화면의 리소스 탭에 있던 열이고, desk 실행 화면이 같은 열을 보여 주는지는 확인하지 못했습니다).
- 세션 기록: **샌드박스를 띄웠습니다 · 받음 N** 줄(웹 화면의 대화 기록에 있던 줄입니다).
- 작업 분해 지표: `metrics.bootRxBytesTotal`(레인 + 통합 기동의 수신 바이트 합).
- 협업 벤치 요약 표: **기동 수신(중앙값)** 열.

### 절차

같은 프로젝트로 캐시를 비운 기동과 캐시가 찬 기동을 비교합니다.

1. **캐시를 비우고 첫 기동을 잰다.** `docker builder prune`는 **쓰지 마세요** — 이 PC의 모든 프로젝트 빌드 캐시를 지워 다른 프로젝트에 영향을 줍니다. 대신 공유 캐시 볼륨을 지우고(있는 것만) `JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1`로 `boot-probe`를 돌립니다. 실행 중인 샌드박스가 쓰는 볼륨은 지워지지 않으므로 그 세션을 먼저 멈춥니다.

   ```bash
   docker volume rm b-studio-cache-pnpm b-studio-cache-gradle   # 있으면. 프로젝트마다 이름이 다르다
   JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1 pnpm studio boot-probe examples/orders --json
   ```

   `JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1`은 **이 샌드박스 프로젝트의 이미지만** `compose build --no-cache`로 빌드하고, 스냅샷 볼륨도 쓰지 않습니다(스냅샷 볼륨을 지우지는 않습니다 — 다른 세션이 쓸 수 있습니다). 다른 프로젝트의 빌드 캐시는 건드리지 않습니다.

2. **캐시가 찬 기동을 잰다.** 같은 프로젝트로 변수 없이 다시 실행합니다.

   ```bash
   pnpm studio boot-probe examples/orders --json
   ```

3. 두 실행의 **수신 바이트**와 **기동 시간**을 표로 비교합니다.

| 실행 | 기동 수신 | 기동 시간 | 비고 |
|---|---|---|---|
| 캐시 없음 | web 114MB · api 27KB · db 29KB | 58.8초 | 공유 캐시 볼륨을 비우고 `JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1`로 실행 |
| 캐시 있음 | web 4.46MB · api 27KB · db 29KB | 22.6초 | 같은 프로젝트로 변수 없이 다시 실행 |

2026-09-29 `examples/orders`, 커밋 7e845fe에서 잰 값입니다. pnpm 저장소 캐시(`b-studio-cache-pnpm`)가 web 기동의 수신을 **96%**, 기동 시간을 **62%** 줄였습니다. api는 Gradle 의존성을 이미지에 구워 두어 두 경우 모두 기동 중 수신이 거의 없습니다. 대신 캐시 없는 빌드에서 받은 의존성은 이미지 빌드 단계라 이 표에 잡히지 않습니다(아래 한계). 베이스 이미지(`FROM`)는 `--no-cache`로도 다시 받지 않습니다.

`boot-probe`는 샌드박스를 띄워 준비될 때까지 기다린 뒤 기동 시간(ms)과 서비스별 수신·송신 바이트(edge 제외)를 내고 곧바로 내립니다(`keep` 없음). `--json`이면 `{"bootMs":…,"network":[{"service":"api","rxBytes":…,"txBytes":…}]}` 한 줄을 출력합니다. 준비에 실패하면 종료 코드 1과 이유를 냅니다(진행 안내는 stdout에 쓰지 않습니다).

### 어떤 볼륨·이미지가 캐시인가

- **공유 캐시 볼륨**: 프로젝트 `compose.yaml`에서 `external: true` + 고정 이름으로 선언한 볼륨입니다(`b-studio-cache-pnpm`, `b-studio-cache-gradle`, `b-studio-cache-uv` 등). 예: `examples/orders`의 `pnpm-store` → `b-studio-cache-pnpm`. 샌드박스를 지워도 남아 다음 기동을 빠르게 합니다.
- **이미지 빌드 캐시**: `docker build`가 남기는 레이어 캐시입니다. 샌드박스 이미지 자체는 세션 정리 때 지워지지만(이름에 세션 id가 붙음) 빌드 레이어는 남아 다음 빌드를 빠르게 합니다. `docker builder prune`는 이 PC의 **모든** 프로젝트 빌드 캐시를 지우므로 캐시 효과를 잴 때 쓰지 말고, 이 프로젝트만 재려면 `JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1`로 실행하세요.
- **스냅샷 볼륨**(`b-studio-snapshot-*`): 설치 결과를 다음 기동의 출발점으로 재사용하는 캐시입니다(`services.*.snapshots`). `JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1`이면 쓰지 않습니다(볼륨은 남습니다 — 다른 세션이 쓸 수 있습니다). 정말 지우려면 사용자가 `docker volume rm b-studio-snapshot-…`로 직접 지웁니다.
- **샌드박스 전용 볼륨**(일반 named volume: `node_modules`, `.next`, DB 데이터 등)은 세션을 멈추면 함께 지워지므로 캐시로 세지 않습니다.

### 한계

- **이미지 빌드 단계에서 받은 것(docker build가 받는 의존성)은 컨테이너 NetIO에 잡히지 않습니다.** 첫 기동의 다운로드가 대부분 빌드 단계에서 일어나면 컨테이너 수신 값은 작게, 기동 시간은 크게 나옵니다. 두 값은 서로 다른 단계를 재므로 함께 봅니다.
- **edge 프록시 컨테이너는 뺍니다.** 서비스 트래픽이 edge를 지나가므로 더하면 이중 계산이 됩니다.

## 원격 미리보기

다른 PC에서 미리보기를 열려면 `JANGSEUNG_PREVIEW_DOMAIN`, `JANGSEUNG_PREVIEW_BIND`, `JANGSEUNG_PREVIEW_PORT`로 호스트 기반 게이트웨이를 구성합니다. TLS 종료 프록시가 원래 `Host` 정보를 보존해야 합니다.

### 원격 브라우저(지나감)

원격 브라우저(미리보기 QA의 서버 소유 브라우저 화면 중계와 입력 되돌리기, ADR-052)는 지웠습니다(ADR-221). desk처럼 터미널 화면에는 브라우저가 없고, 게이트의 화면 확인(Rust CDP 러너, ADR-199)과 탐색형 QA는 그대로입니다. 남은 것은 산출물입니다.

- **산출물 한도**: 화면 확인 단계 스크린샷은 세션 폴더의 `.git/b-studio/artifacts`에 남깁니다. **세션당 최대 200개·50MB**로 제한하고, 넘으면 오래된 실행 폴더부터 지웁니다. 산출물은 세션을 멈춘 뒤에도 남습니다.
- 스크린샷은 모델에 이미지로 보내지 않고 참조 경로만 적습니다(이미지 입력을 받는 모델과 그렇지 않은 모델이 섞여 있어 한쪽에 맞춘 형식이 다른 쪽에서 오류가 되거나 무시되기 때문입니다).

## 여러 명 비교 (Agent Fleet)

같은 요청을 격리된 여러 후보에 한 번씩 보내고 결과를 나란히 비교합니다(API `/api/fleets`, desk의 `Ctrl-b f`). 승자를 골라도 원본에 병합하거나 PR을 만들지 않습니다 — 세션에서 diff와 검증 근거를 확인한 뒤 내보내세요.

- **후보는 `{backend, model}` 짝**입니다. backend는 이 서버의 허용 목록(`JANGSEUNG_MODE` + `JANGSEUNG_BACKENDS`) 안에서만 고를 수 있고, model의 뜻은 backend마다 다릅니다(api=모델 레지스트리 id, 로컬 CLI=그 CLI에 넘길 모델 이름, 비우면 그 백엔드의 기본).
- 후보를 주지 않으면 서버가 기본 후보를 만듭니다. 허용 백엔드가 둘 이상이면 백엔드마다 하나, 하나뿐이면 **같은 백엔드로 두 번**(모델 하나여도 독립 시도 두 개를 비교)입니다.
- CLI 백엔드 후보가 있으면 **멤버를 만들기 전에** 그 CLI 로그인을 확인합니다. 실패하면 Fleet을 만들지 않고 이유를 돌려줍니다(절반만 뜬 비교를 남기지 않습니다).
- 데모 모드에서만 쓸 수 없습니다(준비된 대본이라 비교할 후보가 없습니다).
- **자원 경고**: 멤버 수만큼 샌드박스가 동시에 뜹니다. **Docker 메모리·디스크를 멤버 수만큼 씁니다.** 한 번에 띄울 수 있는 샌드박스 수(VM 메모리·디스크)를 멤버 수 이하로 두세요.
- 비용은 모델 레지스트리에 단가가 있는 api 후보만 계산합니다(구독 CLI는 청구가 없습니다). 멤버가 실행 중 모델을 바꾸면(승격) 모델별 사용량을 카드에 함께 보여 줍니다.

## 세션 브랜치와 PR

원본 프로젝트가 Git 저장소면 스튜디오는 세션 브랜치를 원격에 올리고 PR을 만들 수 있습니다. 호스트마다 토큰을 설정합니다: `JANGSEUNG_GITHUB_TOKEN`, `JANGSEUNG_GITLAB_TOKEN`, `JANGSEUNG_GITEA_TOKEN`. 주소만으로 종류를 알 수 없는 사내 호스트는 `JANGSEUNG_GIT_PROVIDER`(github·gitlab·gitea)로 정하고, 필요하면 `JANGSEUNG_GITHUB_API_URL`, `JANGSEUNG_GITLAB_API_URL`, `JANGSEUNG_GITEA_API_URL`로 API 주소를 바꿉니다. 토큰이 없으면 PR을 만들지 않고 작성 페이지 링크만 보여 줍니다.

올리고 PR을 만들기 전에 미리보기(desk 세션 자세히 `Ctrl-b i`의 올리기 탭, API `POST /api/sessions/<id>/export/preview`)가 점검 결과를 보입니다. 이슈 번호를 넣으면 PR 본문 첫 줄에 `Closes #N`이 들어가 병합할 때 이슈를 함께 닫고, 확인 목록에 다음이 보입니다.

- 이슈 연결 여부와 원격 이슈의 존재·열림 여부. 이슈 조회는 GitHub·Gitea `GET /repos/{owner}/{repo}/issues/{n}`, GitLab `GET /projects/{id}/issues/{iid}`를 씁니다. 조회 실패(네트워크·권한·토큰 없음)는 `?`와 이유로 두고 막지 않습니다.
- 필수 워크플로 단계 기록(`Workflow-Passed` 트레일러)이 없는 커밋 수.
- 턴 상한에 닿아 멈춘 실행이 남긴 체크포인트(`Workflow-Incomplete` 트레일러). 그 뒤에 끝까지 간 요청이 없으면 ✗, 있으면 `?`와 건수로 보입니다. 그런 체크포인트가 없으면 줄이 없습니다.
- 체크포인트로 남기지 않은 변경 수.
- 진행 중인 작업 여부.

누락이 ✗로 보여도 PR 만들기는 막지 않습니다. 사람이 판단해 올립니다.

## 작업 분해 계획 상한

계획이 만들 수 있는 크기와 동시에 도는 레인 수를 설정으로 바꿉니다. 기본값은 지금과 같습니다(작업 6개·레인 3개).

- `JANGSEUNG_MAX_LANES`(1~8, 기본 3): 동시에 돌릴 수 있는 레인 수. 계획 검증과 동시 실행 수(`runTaskGraph`)에 함께 쓰입니다.
- `JANGSEUNG_MAX_PLAN_TASKS`(1~16, 기본 6): 한 계획이 만들 수 있는 작업 수. 계획 프롬프트와 검증에 함께 쓰입니다.
- 설정은 **시작할 때 한 번** 읽습니다. 잘못된 값(정수가 아니거나 범위 밖)이면 기본값으로 돌리고 이유를 경고 로그(`[b-studio] …`)로 남깁니다.
- **한계:** 기본 3을 넘는 레인은 아직 재 보지 않았습니다. 레인이 늘 때 게시판 통신 비용과 통합 실패가 어떻게 변하는지는 다음 실험의 몫입니다. 계획 프롬프트에도 그 실행의 상한을 그대로 알려 주므로, 올린 만큼 모델이 더 나눌 수 있습니다.
- **게시판 예산과 함께 보세요**: 게시판 한도(레인당 쓰기 8개·읽기 32KB·한 번에 20개)는 **레인 수와 무관하게 레인당**입니다. 레인이 늘면 한 레인이 읽어야 할 메모(다른 레인의 것 포함)가 늘어나므로 예산에 먼저 걸려 잘릴 수 있습니다 — 레인을 3개 넘게 올릴 때는 읽기 예산(`readLimit`·`readBytesPerLane`)을 함께 늘려야 할 수 있습니다(지금은 그대로 둡니다).

## 작업 분해 계획과 이슈

작업 분해 화면에서 계획을 승인할 때 "이슈로 올리기"를 고르면(기본 켬), 프로젝트가 원격 저장소이고 그 호스트의 토큰이 있을 때만 추적 이슈와 작업별 하위 이슈를 만듭니다(PR 생성과 같은 판정). 추적 이슈 제목은 `[작업 분해] <요청 앞 60자>`이고, 본문에 요청 전문(4,000자 상한), 레인·작업·쓰기 범위·의존 관계 표, "b-studio 작업 분해 계획 <id>에서 만들었습니다"가 들어갑니다. 작업별 하위 이슈 본문에는 작업 요청·쓰기 범위·레인·의존이 들어갑니다.

GitHub는 하위 이슈 API(`POST /repos/{owner}/{repo}/issues/{n}/sub_issues`, `sub_issue_id`는 이슈 번호가 아니라 id)로 연결하고, Gitea·GitLab은 그 API가 없어 추적 이슈 본문에 `- [ ] #N 제목` 체크리스트로 남깁니다. 이슈 올리기는 레인 실행과 별개로 돌며, 실패해도 계획 실행·상태 전이는 바뀌지 않고 이유만 계획 카드에 남습니다. 이미 이슈를 만든 계획은 다시 만들지 않습니다.

통합 세션이 어떤 작업 분해 계획의 통합 세션이면, 그 세션의 PR 미리보기는 그 계획의 하위 이슈 번호를 기본값으로 채웁니다. 미리보기의 이슈 입력은 쉼표로 여러 번호를 받고, PR 본문 첫 줄들에 `Closes #N`을 하나씩 넣습니다.

## 백업과 복구

세션·체크포인트, DB 덤프, 사용량 기록, 인증 설정, 모델 레지스트리를 백업하세요. 소스 코드와 데이터베이스 내용이 포함될 수 있으므로 암호화와 보존 기간을 조직 정책에 맞추고 실제 복구 훈련을 수행해야 합니다.

## 운영 전 체크리스트

- [ ] API 인증과 관리자 목록을 설정했다.
- [ ] TLS와 인증 프록시 우회 방지를 확인했다.
- [ ] 모델 및 사용자 토큰 한도를 설정했다.
- [ ] 세션·사용량 경로를 영속 볼륨에 두었다.
- [ ] 프로젝트별 `resources`, `network.egress`, `secrets`를 검토했다.
- [ ] Docker 소켓 권한을 최소화했다.
- [ ] 백업과 복구, DB 마이그레이션 롤백 절차를 시험했다.
- [ ] [보안 정책](../SECURITY.md)의 알려진 경계를 검토했다.
