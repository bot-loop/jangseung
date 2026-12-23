# jangseung

[![CI](https://github.com/bot-loop/jangseung/actions/workflows/ci.yml/badge.svg)](https://github.com/bot-loop/jangseung/actions/workflows/ci.yml)

> 에이전트의 완료 선언을 믿지 않는 멀티에이전트 개발 런타임. 후보마다 독립 Git 작업 공간과 샌드박스에서 실행하고 재시작·API 계약·화면·테스트로 검증한 변경만 체크포인트로 남깁니다.

- 에이전트는 틀린 코드로도 결과 파일만 생기면 완료라고 보고합니다.
- 그래서 jangseung은 완료 판정과 성공 판정을 분리합니다.
  - → 에이전트가 끝났다고 말하면 플랫폼이 서비스를 다시 띄우고 준비 상태·API 계약·실제 브라우저 화면·테스트로 확인한 뒤에야 변경을 남깁니다.
- IDE를 대신하려는 도구는 아닙니다. 여러 에이전트의 작업을 운영하는 제어 계층입니다.

<img src="docs/images/desk-space.png" width="760" alt="터미널 작업대의 카드 화면. 왼쪽에 스페이스(프로젝트) shop과 blog가 있고, 오른쪽에 shop의 에이전트 네 개가 카드로 놓였다. 카드마다 픽셀 그림, 이름, Claude·Codex 배지, 상태(작업 중, 권한 대기, 끝남, CLI 대기), 지금 하는 일, 검증 결과·체크포인트·토큰, 그 계정의 5시간·주간 사용량 막대가 있다">

## 화면은 터미널 하나입니다

웹 화면은 없습니다. `pnpm studio` 하나로 스튜디오를 뒤에서 띄우고 터미널 작업대(`studio desk`)를 엽니다. Ghostty·iTerm2 같은 터미널에서 그대로 씁니다.

- 카드 화면: 왼쪽 스페이스(프로젝트)를 고르면 그 프로젝트의 에이전트가 카드로 뜹니다. 카드마다 상태, 지금 하는 일, 서브에이전트, 검증 결과, 토큰, 그 계정의 5시간·주간 사용량이 보입니다. 카드를 고르면 그 AI의 터미널 칸으로 들어갑니다.
- 칸 화면: 터미널 하나에 여러 AI CLI(Claude Code·Codex)를 1·2·4칸으로 띄웁니다. 칸의 CLI는 스튜디오가 들고 있어 desk를 나가도 계속 돌고, 스튜디오를 다시 띄우면 지난 대화를 이어 붙입니다. 복사 모드, 마우스, 알림, 검증 밖의 그냥 셸 칸이 있습니다.
- 봐야 할 것 먼저: 사이드바와 카드는 권한·질문을 기다리는 세션, 오류, 끝났지만 아직 안 본 세션 차례로 위에 옵니다. `Ctrl-b j`는 다음에 볼 세션 칸으로 가고, `Ctrl-b Space`는 모든 세션을 급한 순으로 보이는 빠른 전환 목록, `Ctrl-b m`은 에이전트와 서브에이전트를 나무로 보는 목록이고, 카드 화면에서 `s`는 고른 세션 안(메인과 서브에이전트의 카드와 코드 조각, `Enter`로 서브에이전트의 활동 기록)을 보입니다. 사이드바는 세션 아래에 작업 중인 서브에이전트를 한 줄씩 펴고(`Ctrl-b →`로 모두, `←`로 접기, 줄에서 `Enter`는 활동 기록), 에이전트 안에서 `p`는 활동 기록을 화면 분할 칸에 고정해 세션 터미널과 나란히 봅니다. 보고 있는 칸은 알리지 않습니다.
- 코드를 넓게 보고 바로 치기: `Ctrl-b z`는 고른 칸 하나를 화면 가득 키워 AI가 고친 코드와 테스트 결과를 넓게 보고 아래 입력란에 다음 요청을 칩니다. `Ctrl-b d`(지금 변경)는 마지막 체크포인트 뒤에 바뀐 파일과 diff를 보이고, 줄마다 의견을 달아 `S`로 묶어 그 세션의 입력란에 넣습니다.
- 그 밖의 화면: 사용량(`Ctrl-b u`), 설정(`Ctrl-b g`: 계정·로그인·그림·라우팅 규칙표·테마·키), 기록(`Ctrl-b h`), 세션 자세히(`Ctrl-b i`: 체크포인트·diff·확인·올리기), 요구사항·문서(`Ctrl-b e`), 작업 나누기(`Ctrl-b t`), 여러 AI 비교(`Ctrl-b f`). 키는 `Ctrl-b ?`로 봅니다.

터미널의 요청도 게이트를 지나야 체크포인트가 됩니다. 쓰는 방법은 [시작하기 8장](docs/getting-started.md#8-내-ai로-나눠-보내기와-터미널-작업대)에 있습니다.

<img src="docs/images/desk-agents.png" width="760" alt="에이전트 나무 목록. 세션이 부모 줄(상태, 제목, AI 배지, 지금 하는 일, 경과)이고 그 세션이 띄운 서브에이전트가 ├ └ 로 들여쓴 자식 줄이다. 작업 중인 서브에이전트는 맡긴 일과 지금 도구와 몇 분째인지, 3분 넘게 조용하면 노랑 소식 없음 경고, 끝난 것은 결과 한 줄이 있다. 서브에이전트가 없는 세션은 부모 줄만 있다. 사진의 세션과 숫자는 가짜 값이다">

<img src="docs/images/desk-inside.png" width="760" alt="에이전트 안 화면. 세션 하나의 메인 카드와 서브에이전트 다섯 개의 카드가 격자로 놓였다. 카드마다 그림, 이름, 상태, 지금 하는 일, 읽기·고침·실행 횟수와 코드 조각이 있다. 고친 파일은 파일 이름과 지운 줄(빨강)·쓴 줄(초록), 실행은 명령과 실패 까닭, 읽기는 최근 대상이 보이고, 비밀 파일은 내용 대신 보이지 않는다는 글이 있다. 사진의 세션과 코드는 가짜 값이다">

<img src="docs/images/desk-activity.png" width="760" alt="서브에이전트 활동 기록 화면. 항목이 시간순으로 시각, 도구, 대상, 상태, 걸린 시간과 함께 나오고, 고친 항목은 지운 줄과 쓴 줄, 실행한 항목은 명령과 결과, 거절된 쓰기는 까닭이 있다. 사진의 세션과 코드는 가짜 값이다">

<img src="docs/images/desk-pinned.png" width="760" alt="활동 기록을 칸에 고정한 화면. 왼쪽 칸은 세션 터미널이고 오른쪽 두 칸은 서브에이전트(테스트 실행, 결제 이벤트 정리)의 활동 기록이다. 활동 기록 칸에는 항목, diff, 명령과 결과가 계속 갱신되며 보인다. 사이드바에는 작업 중인 서브에이전트가 세션 줄 아래에 ├ └ 가지로 한 줄씩 펼쳐지고 끝난 것은 끝남 1로 접혀 있다. 사진의 세션과 코드는 가짜 값이다">

<img src="docs/images/desk-panes.png" width="760" alt="칸 화면. 왼쪽 사이드바에 스페이스와 세션이 있고, 오른쪽 두 칸에 Claude Code와 Codex 터미널이 있다. Claude 칸은 주문 모듈 파일을 고치는 중이고, Codex 칸은 pnpm test 실행 권한을 묻고 있다">

<img src="docs/images/desk-zoom.png" width="760" alt="크게 보기 화면(Ctrl-b z). 사이드바 옆의 터미널 칸 하나가 화면을 채운다. Claude Code가 주문 모듈을 읽고, 호출부를 찾고, 고친 코드를 지운 줄(빨강)과 쓴 줄(초록)로 보이고, 테스트 18개 통과와 체크포인트를 남겼다는 답을 낸다. 맨 아래 입력란에 사람이 다음 요청(결제 실패 경로 테스트도 같이 보강해 줘)을 치는 중이다. 사진의 세션과 코드는 가짜 값이다">

<img src="docs/images/desk-changes.png" width="760" alt="지금 변경 화면(Ctrl-b d). 맨 위에 브랜치, main보다 앞선 커밋 수, 파일 3개와 더한·뺀 줄 수, 의견 2개가 있다. 왼쪽은 바뀐 파일 목록이고 오른쪽은 고른 파일 apps/shop/order.ts의 diff를 줄 번호와 함께 지운 줄(빨강)과 쓴 줄(초록)로 보인다. diff 줄 밑에 사람이 단 의견 두 개(검증 실패 오류 테스트를 넣어 달라, 다음 판에서 지울 예정이라고 주석을 달라)가 노랑으로 보이고, 아래 줄에 의견을 묶어 그 세션의 입력란에 넣는 S 키가 있다. 사진의 세션과 코드는 가짜 값이다">

## 핵심 설계 세 가지

### 완료는 플랫폼이 판정합니다

- 검증 게이트가 바뀐 서비스를 재시작하고 HTTP 준비 상태, OpenAPI 계약, 실제 Chromium 화면, 테스트, 리뷰를 직접 실행합니다.
- 모델의 자기 보고는 판정에 쓰지 않습니다.
- 통과한 단계는 커밋 트레일러로 남습니다.
- 에이전트를 거치지 않고 편집기로 바꾼 변경도 `studio verify`로 같은 게이트에 넣을 수 있습니다.

### 후보마다 전용 작업 공간을 받습니다

- 후보마다 전용 Git 복제본·브랜치·샌드박스(Docker)를 받아 병렬 작업이 서로의 파일과 실행 환경을 덮지 않습니다.
- 자원 한도, 네트워크 허용 목록, 시크릿 가림, 보호 경로, 사내 API 정책 프록시를 `studio.yaml` 한 곳에서 겁니다.
- 작업을 레인으로 나누면 레인마다 선언한 쓰기 범위를 실행기가 강제합니다.

### 통과한 변경만 남습니다

- 게이트를 통과한 파일과 그 시점의 데이터베이스 상태만 체크포인트로 저장합니다.
- 실패하거나 취소한 변경은 되돌립니다.
- Git 커밋과 PostgreSQL 덤프를 같은 시점으로 묶어 두므로 세션이 죽어도 마지막으로 검증된 상태로 복구합니다.

## 핵심 결과

기능이 나아졌다는 주장은 같은 과제를 반복 실행한 결과로만 합니다. 가설은 실행 전에 이슈에 먼저 적고 성공 비교는 Fisher 정확 검정으로 판정합니다.

- 실험 열여덟 번(E1~E18)의 질문과 결과는 모두 [실험 기록](docs/experiments.md)에 있습니다.
- 아래 표는 그중 판단이 갈렸던 문제를 어려운 순서로 적었습니다.
  - → 위쪽일수록 실험하거나 실제 환경에서 재현하지 않으면 고를 수 없었던 문제입니다.
  - → 아래로 갈수록 기반 지식으로 답이 좁혀집니다.

| 문제 | 무엇이 충돌했나 | 고른 것과 그 대가 | 근거 |
|---|---|---|---|
| **엮인 작업의 병렬화**<br>인터페이스로 묶인 두 작업(api 응답 ↔ web 화면)을 레인으로 나눠 병렬 실행하면 통합에서 맞물리는가 | 병렬 속도 ↔ 레인 경계에서 생기는 통합 실패 | 격리 병렬 **4/9**(실패 5건 모두 레인 경계의 필드 불일치, 5건 다 **각자 게이트는 통과한 거짓 성공**). 계약을 먼저 게시하는 전략으로 **9/9**. 사전에 정한 비교 S2 9/9 대 S1 4/9(**p = 0.029**). 결과를 본 뒤 묶은 계약 공유 17/18 대 비공유 9/18(p = 0.007)은 탐색 결과입니다 | [E1](docs/experiments.md#2026-09-29-e1-격리-병렬-기준선) · [E2](docs/experiments.md#2026-09-29-e2-조율-전략-s2s5) · [ADR-059](docs/decisions.md#adr-059-계약으로-엮인-병렬-작업은-계약을-먼저-게시하고s2-조율은-켤-때만-한다) |
| **샌드박스 포트·DNS: 실제 환경에서만 드러난 제약**<br>포트가 비었는지 호스트에서 확인했는데 실제 바인드는 공유 VM 안에서 일어났다. 403 하나로는 정책 위반인지 상류 DNS 장애인지 구별이 안 됐다 | 확인의 단순함 ↔ 정확함(바인드가 실제로 일어나는 자리를 보기). 보안 경계 유지(사설 주소 재바인딩 방어) ↔ 장애 원인 구분 | 포트는 40000~59999 대역을 먼저 시도하고 충돌하면 세트 전체를 재시도(최대 3회) — **재시도가 실제 방어선**. DNS 조회 실패는 403 대신 502 + 전용 헤더로 나누고 감사 로그 `decision`을 `error`로 분리. 벤치는 environment가 연달아 2회 실패하면 멈춰, **18회 중 14회·약 5시간** 반복된 사고를 다음부터 막음 | [ADR-121](docs/decisions.md#adr-121-미리-고를-호스트-포트는-4000059999-대역에서-먼저-찾고-그래도-충돌하면-전부-다시-뽑아-재시도한다) · [ADR-124](docs/decisions.md#adr-124-네트워크-상류-장애dns-실패와-정책-거부를-구별하고-벤치는-environment-연속-실패에서-멈춘다) |
| **토큰 2배의 원인**<br>같은 과제에서 jangseung이 그냥 Claude Code보다 토큰을 2배 쓴다. 고정 문맥 때문인가, 반복 읽기 때문인가 | 신뢰성(게이트·자가 확인이 많을수록 안전) ↔ 토큰 비용 | 호출 단위로 쪼개 보니 고정 문맥은 오히려 **1/6**, 추가분의 **78%가 도구 결과 재읽기**(32.7%가 게이트와 겹치는 `run_in_service` 확인). 겹치는 자가 확인을 줄이자(lean) 성공률은 9/9 그대로 지키면서 토큰 **−41%**(24.9만, p = 0.164라 9쌍으로는 경향까지만) | [E3](docs/experiments.md#2026-09-29-e3-기준선예산승격) · [E6](docs/experiments.md#2026-09-30-e6-토큰-출처-분해) · [E7](docs/experiments.md#2026-09-30-e7-자가-확인-lean) · [ADR-064](docs/decisions.md#adr-064-에이전트는-게이트가-하는-확인을-되풀이하지-않는다자가-확인-lean을-기본으로) |
| **계획-실행 분리는 기본 끔**<br>계획은 큰 모델, 실행은 작은 모델로 나누면 비용이 줄어드는가 | "모델을 나누면 싸진다"는 통념 ↔ 작은 과제에서 생기는 계획 오버헤드 | 분리 시 성공 1건당 **$1.49**, Sonnet 단독($0.23)의 **538%**(9쌍 중 8쌍에서 분리가 비쌈, p = 0.008). 계획을 "요청 범위의 최소 변경"으로 좁혀도 $0.30으로 Sonnet 단독보다 **27% 비쌈**(계획 고정비 43%) 그래서 작은 과제에서는 기본값을 꺼 둔다 | [E8](docs/experiments.md#2026-09-30-e8-계획-실행-분리) · [E9](docs/experiments.md#2026-10-01-e9-좁힌-계획의-분리-실행) · [ADR-075](docs/decisions.md#adr-075-계획은-큰-모델로-한-번-세우고-실행은-작은-모델로-한다) |
| **자동 모델 선택 기각**<br>claude-code의 자동 모델 선택(auto)이 Sonnet 고정보다 싼가 | auto가 Sonnet 고정보다 쌀 거라고 봤다 ↔ 위험 판정은 요청의 의도가 아니라 단어만 본다 | auto **8/9·$0.446**, Sonnet **7/9·$0.234**(**+91%**, 성공률 차이는 p = 1.0). 비용 차는 전부 한 과제(order-summary)에서 나왔고 원인은 샘플 값 "결제 완료(PAID)"의 "결제"가 위험 키워드에 걸려 3번 모두 처음부터 Opus를 고른 것이었다(과제 안에서 모델을 바꾼 횟수는 0회). 그래서 결제 도메인에는 auto를 권하지 않고 Sonnet 고정을 기본으로 둔다 | [E10](docs/experiments.md#2026-10-07-e10-자동-모델-선택) |
| **게시판 topology 기각**<br>레인끼리 서로 읽는 조율 게시판(mesh)을 중앙만 거치게(star) 좁히면, 성공을 지키면서 통신을 줄일 수 있는가 | "읽기 경로를 끊으면 통신이 준다"는 가설 ↔ 실제로 읽는 시점 | mesh **7/9** 대 star **5/9**(p = 0.620, 유의하지 않음). mesh의 읽기 바이트 중앙값이 **0** — 계약을 게시하기 전에 이미 읽어서 쳐낼 통신이 거의 없었다. 결과를 가른 건 게시판 구조(topology)보다 읽는 시점이었다. 그래서 S2(계약 먼저)를 기본으로 둔다 | [E11](docs/experiments.md#2026-10-05-e11-게시판-topology) · [ADR-059](docs/decisions.md#adr-059-계약으로-엮인-병렬-작업은-계약을-먼저-게시하고s2-조율은-켤-때만-한다) |
| **레인마다 다른 CLI를 섞으면 무엇이 깨지나**<br>api 레인은 Claude Code, web 레인은 Command Code로 돌리면 게시판으로 계약을 주고받아 통합까지 가는가 | Claude 구독 사용량 절감 ↔ 레인마다 같은 도구 계약이 있다는 전제, 그리고 총 토큰·시간 | 1차 혼합 **4/9** 대 Claude 단독 **9/9**(p = 0.029). Command Code 실행기가 게시판 도구를 받지 못해 web 레인이 계약을 읽지 못했다. 배선을 고친 재측정에서 혼합 **9/9**, Claude 토큰은 단독의 **23%**. 대가는 Command Code 1,818만 토큰과 종단 시간 2.5배(11.1분 대 4.5분) | [E12](docs/experiments.md#2026-10-07-e12-혼합-런타임-게시판) |

아래 둘은 기반 지식으로 답이 좁혀집니다. 다만 그 지식이 실제 결정에 쓰였는지는 수치로 남겼습니다.

| 문제 | 근거 지식 | 적용과 대가 | 근거 |
|---|---|---|---|
| **완료 선언과 검증 분리**<br>에이전트의 "끝났다"는 보고를 완료 조건으로 쓸 수 있는가 | 자동화의 완료 보고와 결과 정합성은 분리해야 한다 | 모델 호출을 인터페이스로 분리하고 `end_turn` 뒤 게이트가 재시작·계약·화면·테스트·리뷰를 직접 실행한 다음에만 체크포인트. 실행 수단이 없는 필수 단계는 설정을 불러올 때 거부해 "0건 실패"가 "검사 안 함"처럼 보이지 않게 함. 대가는 요청마다 선언한 테스트를 전부 다시 돌리느라 게이트가 느려진다는 것 | [ADR-010](docs/decisions.md#adr-010-에이전트-루프-직접-작성한-루프와-스튜디오-검증-게이트) · [ADR-049](docs/decisions.md#adr-049-워크플로-강제-필수-단계는-게이트가-직접-실행해-통과-기록을-남겨야-완료다) |
| **체크포인트는 Git+DB 묶음**<br>검증 통과 변경만 남기고 실패분은 되돌리려면 무엇을 단위로 묶나 | Git 커밋을 체크포인트로 쓰는 버전 관리 패턴 + 같은 시점 스냅숏으로 상태 일관성 유지 | 통과 시 커밋, 실패 시 `reset --hard`+`clean -fd`로 되돌리고 같은 시점 PostgreSQL 덤프를 같이 저장. 사용자 전역 훅·서명 설정과 부딪히지 않도록 전용 커밋 설정을 둠. 대가는 되돌리기가 이후 체크포인트를 지우는 작업이라 화면에서 한 번 더 확인받는 것 | [ADR-018](docs/decisions.md#adr-018-세션-체크포인트-검증을-통과한-변경만-남긴다) |

- 명세 문서 하나로 Spring Boot + Next.js + PostgreSQL 게시판을 jangseung 화면만으로 끝까지 만들었습니다.
  - → 요구사항 20개 추출, 이슈 20개 발행, 레인 3개 통합, PR 생성과 자동 리뷰, 병합 뒤 새 세션의 화면 확인까지 한 바퀴를 두 번 돌렸습니다.
  - → 둘째 바퀴는 첫 바퀴가 병합된 main에서 요청 1건을 다시 PR까지 보낸 것입니다.
- 두 바퀴에서 걸린 마찰 84건을 번호 붙여 기록했습니다.
  - → 오해였던 1건을 뺀 83건을 jangseung PR 53개(#299~#387, #409·410·413·415·417·421·425·427)와 실행 환경 업그레이드 1건(lima·colima)으로 고쳤습니다.
- 테스트는 끝까지 91개 통과(백엔드 49·프론트 42)로 늘었습니다([검증 기록](docs/verification.md#명세-기반-풀스택-도그푸딩)).

## 그 밖의 기능

영역별 상태와 검증 범위는 [구현 상태와 일정](docs/status.md)에 따로 적었습니다.

| 영역 | 무엇을 하나 |
|---|---|
| 작업대 | 여러 세션을 카드와 터미널 칸으로 함께 보고, 체크포인트·diff·로그·미리보기 주소를 터미널에서 본다 |
| 작업 분해 | 한 요청을 레인으로 나눠 병렬 실행하고 통합 결과를 같은 게이트로 다시 검증한다. 계획은 사람이 승인한다 |
| Agent Fleet | 같은 요청을 2~4개 후보로 펼쳐 비교한다 |
| AI 나눠 보내기 | 등록한 AI(Claude Code·Codex·Command Code 등) 중 하나를 요청마다 내가 쓴 규칙표로 골라 보낸다. 게이트가 판정한 결과를 AI·모델·작업 종류별로 모아 보이고, 고를 때 그 기록을 옆에 보인다(자동으로 고르지는 않는다) |
| 터미널(실험) | 세션마다 이 컴퓨터의 Claude Code·Codex CLI 터미널을 띄우고, 터미널의 요청도 같은 게이트를 지나야 체크포인트가 된다. 계정을 여럿 등록해 계정마다 설정 폴더로 띄운다 |
| 모델·런타임 | Anthropic·OpenAI 호환·Gemini API와 구독 CLI(Claude Code·Codex·Command Code·OpenCode·Gemini CLI)를 하나의 도구 계약으로 묶는다. 레인마다 다른 CLI를 붙일 수 있다 |
| 토큰 | 요청·세션·사용자별 한도, 턴별 문맥 분석, 비용 보고서. 터미널 실행은 CLI의 공식 텔레메트리로 세고, 메인 CLI와 그 안의 서브에이전트별 토큰·하는 일·할 수 있는 범위를 `studio desk`에서 펼쳐 본다. 구독 계정마다 5시간·주간 한도도 본다 |
| 요구사항 | 명세에서 요구사항(EARS·시나리오)을 뽑아 이슈 발행, 추적 매트릭스, 올리기 전 점검, PR 생성과 자동 리뷰로 잇는다. 고칠 것이 남은 요구사항 수와 Ready 배지를 보인다 |
| 저장소 | GitHub·Gitea 이슈·PR을 터미널 작업대에서 본다 |
| 실행 환경 | 샌드박스 로그·자원 |
| 앱 | 터미널 작업대(`studio desk`)와 CLI. 웹 화면과 데스크톱 앱은 없다 |

## 빠른 시작

### Homebrew로 설치(macOS)

```bash
brew install --cask bot-loop/jangseung/jangseung
jangseung             # 스튜디오를 뒤에서 띄우고 desk를 연다. Ctrl-b n 새 요청, Ctrl-b q 나가기
jangseung stop        # 뒤에서 도는 스튜디오 끄기
jangseung update      # 새 판으로 올리기(설치한 tap으로 brew upgrade --cask <tap>/jangseung)
```

- macOS 13 이상, Apple Silicon·Intel. 묶음에 Node가 들어 있어 Node·pnpm·Rust를 따로 설치하지 않습니다.
- 2026-12-23 전에 `dj258255/jangseung` tap으로 설치했다면 한 번만 `brew trust bot-loop/jangseung` 뒤 `brew upgrade --cask bot-loop/jangseung/jangseung`으로 올리세요. 저장소가 `bot-loop`로 옮겨진 뒤 Homebrew가 tap 이름을 바꾸고, 새 이름은 믿는 tap이 아니라서 v0.5.0의 `jangseung update`가 실패합니다([트러블슈팅 1240](docs/troubleshooting.md#1240-저장소를-옮긴-뒤-homebrew가-tap-이름을-bot-loop로-바꾸고-신뢰가-풀려-v050의-jangseung-update가-실패한다)).
- Docker Desktop 또는 Colima, 로그인된 Claude Code CLI가 필요합니다.
- 묶음은 Apple 서명·공증을 하지 않았습니다. 설치 단계에서 받은 파일의 격리 표시를 지우고, 받은 파일은 cask의 sha256으로 확인합니다([ADR-305](docs/decisions.md)).
- 하루 한 번 새 판을 확인해 알립니다. 끄려면 `JANGSEUNG_NO_UPDATE_CHECK=1` 또는 `~/.config/jangseung/desk.json`의 `"updateCheck": false`.

### 소스에서 실행

준비물은 Node.js 22 이상, pnpm 10.29.3, Rust 툴체인(cargo, [rustup](https://rustup.rs)), Docker Desktop 또는 Colima입니다. `pnpm install`이 막는 검사 판정의 Rust 모듈을 함께 빌드하고, `pnpm studio`는 뜨기 전에 공개 포트를 여는 Rust 앞단(`cargo build --release -p jangseung-server`, 미리 빌드하려면 `pnpm build:server`)을 빌드합니다. 에이전트를 실행하려면 `ANTHROPIC_API_KEY` 또는 로그인된 Claude Code CLI가 필요합니다.

```bash
git clone https://github.com/bot-loop/jangseung.git
cd jangseung
corepack enable
pnpm install
pnpm studio up examples/orders
```

준비가 끝나면 터미널에 웹 미리보기와 OpenAPI 주소가 표시됩니다. `Ctrl+C`를 누르면 컨테이너와 샌드박스 전용 볼륨을 정리합니다.

터미널 작업대는 한 명령으로 엽니다. 스튜디오를 브라우저 없이 뒤에서 띄우고(이미 떠 있으면 재사용) 바로 desk가 열립니다. 먼저 `pnpm cli:install`로 `jangseung` 명령을 설치하면(`~/.local/bin/jangseung`) 어느 폴더에서든 칠 수 있습니다. 저장소 안에서는 `pnpm studio`가 같은 명령입니다.

```bash
pnpm cli:install      # ~/.local/bin/jangseung을 만든다(한 번만)
jangseung             # Ctrl-b n 새 요청, Ctrl-b q 나가기
jangseung stop        # 뒤에서 도는 스튜디오 끄기
```

스크립트에서는 같은 세션을 명령으로 다룹니다(`jangseung ls·new·send·keys·wait·read·status·events`, 세션 멈추기는 `jangseung stop --session <id>`). 모두 `--json`을 받고, `wait`는 상태를 종료 코드로 알립니다. 게이트·권한·소유자 검사는 서버가 그대로 하고 이 명령들은 서버 API를 부르기만 합니다. 예제와 종료 코드 표는 [시작하기의 "스크립트로 제어하기"](docs/getting-started.md#스크립트로-제어하기)에 있습니다.

```bash
id=$(jangseung new orders "주문 목록에 페이지네이션을 넣어 줘")   # 규칙으로 AI를 골라 터미널로 보낸다
jangseung wait "$id" --for idle --timeout 900               # 0이면 쉬는 중이고 게이트 통과, 1이면 게이트 실패
jangseung read "$id" --lines 40                             # 터미널 화면의 마지막 40줄
```

스크립트에서 바로 요청하려면 위의 `jangseung new`·`wait`·`read`를 씁니다.

휴대폰에서는 Expo 앱(`apps/mobile`)으로 같은 와이파이의 세션 카드·터미널을 보고 키를 보냅니다. 설치와 쓰는 법은 [휴대폰 앱](docs/phone-app.md)에 있습니다(실제 기기 확인 전).

계약을 깨는 요청(`--allow-breaking`)과 인증 방식은 [시작하기](docs/getting-started.md)에 정리했습니다.

## 작동 방식

```mermaid
flowchart LR
  U[사용자] --> UI[터미널 작업대 / CLI]
  UI --> R[모델 라우터]
  R --> A[에이전트 루프]
  A --> S[격리된 샌드박스]
  S --> W[Web]
  S --> B[API]
  S --> D[(Database)]
  A --> G[검증 게이트]
  G -->|통과| C[Git + DB 체크포인트]
  G -->|실패| A
```

1. `@jangseung/spec`이 `studio.yaml`과 `compose.yaml`의 일관성을 확인합니다.
2. `@jangseung/sandbox`가 서비스별 격리 환경과 edge 프록시를 만듭니다.
3. `@jangseung/agent`가 제한된 파일·명령·HTTP 도구로 작업합니다.
4. 검증 게이트가 바뀐 서비스를 재시작하고 준비 상태와 API 계약을 확인합니다.
5. 통과한 파일과 DB 상태만 체크포인트로 저장합니다.

구조와 경계는 [아키텍처 문서](docs/architecture.md), 선택의 근거는 [ADR](docs/decisions.md)에 정리되어 있습니다.

## 저장소 구조

| 경로 | 무엇 | 왜 여기에 |
|---|---|---|
| `apps/cli/` | 터미널 작업대(`desk`)와 `studio up`·`launch`·`stop`·`agent`·`verify`·`workflow`·`boot-probe`·`auth`·`sandbox prune` 명령 | 화면과 터미널 진입점을 한 곳에 묶는다 |
| `apps/studio/` | 스튜디오 서버(화면 없는 API. 세션·게이트·체크포인트·계정·사용량)와 `bench/` 실험 하네스 | 서버와 실험 벤치가 같은 모델·게이트 코드를 호출해 같이 둔다 |
| `packages/spec/` | `studio.yaml` 스키마와 compose 교차 검증 | CLI·서버가 같은 로더를 공유해야 한다 |
| `packages/sandbox/` | Docker 샌드박스, edge 프록시, 정책 경계 | 격리 실행이라는 한 책임을 독립 패키지로 둔다 |
| `packages/agent/` | 에이전트 루프, 도구, 모델 라우터, 검증 게이트, 체크포인트 | 신뢰 장치의 본체. CLI·서버 모두 이 패키지를 부른다([공구함](docs/toolkit.md)) |
| `examples/orders/` | web + api + PostgreSQL 예제 프로젝트 | 모든 실험·E2E·도그푸딩이 쓰는 공통 과제 |
| `examples/pipeline-lint/` | Argo·Airflow·쿠버네티스·Helm 정의를 `workflow.tests`로 정적 검사하는 예제 | 웹 앱이 아닌 저장소에도 게이트를 쓰는 구성을 보인다 |
| `config/` | 모델 레지스트리 예시 | 공급자·단가 설정을 코드 밖에 둔다 |
| `docs/` | 사용자·운영·설계 문서, ADR, 실험 보고서 | 코드와 같은 저장소에서 같이 버전이 올라간다 |

## 주요 명령

| 명령 | 용도 |
|---|---|
| `jangseung up <path>` | 프로젝트를 샌드박스에서 실행 |
| `jangseung` | 스튜디오를 뒤에서 띄우고 바로 터미널 작업대를 연다(실험) |
| `jangseung launch` · `jangseung stop` | 스튜디오를 화면 없이 백그라운드로 켠다 · 끈다 |
| `jangseung desk` | 띄워 둔 스튜디오의 세션 터미널을 터미널 하나에서 나란히 쓴다 |
| `jangseung ls` · `new` · `send` · `keys` · `wait` · `read` · `status` · `events` | 스크립트에서 세션을 만들고 보내고 기다리고 읽는다(`--json`, 종료 코드) |
| `jangseung update [--check] [--yes]` | 설치본(brew)을 새 판으로 올린다. `--check`는 새 판이 있는지만 본다(종료 코드 0 최신 · 10 새 판 있음 · 11 확인 못 함). 하루 한 번 새 판을 알리며 끄는 법은 [시작하기](docs/getting-started.md#새-판-확인과-업데이트) |
| `jangseung stop --session <id>` | 세션 하나를 멈춘다(옵션 없는 `stop`은 스튜디오 끄기) |
| `jangseung verify <path>` | 편집기로 바꾼 지금 변경을 같은 게이트로 확인(체크포인트는 만들지 않음) |
| `jangseung workflow <path>` | `studio.yaml`이 강제하는 단계·테스트·화면 확인·보호 경로를 보여 준다 |
| `jangseung boot-probe <path>` | 샌드박스를 띄워 기동 시간과 서비스별 전송량을 재고 내린다 |
| `jangseung sandbox prune [--dry-run]` | jangseung이 만들었지만 쓰지 않는 Docker 자원을 찾아 지운다 |
| `jangseung auth token <name>` | 스튜디오 token 모드용 토큰 생성 |
| `pnpm test` | 단위 테스트 실행 |
| `pnpm typecheck` | 전체 워크스페이스 타입 검사 |

전체 옵션과 운영 절차는 [운영 가이드](docs/operations.md)에 있습니다.

## `studio.yaml` 최소 예시

```yaml
version: 1
name: orders

services:
  web:
    source: managed
    template: nextjs
    path: web
    port: 3000
    preview: browser
    ready: { path: /, timeoutSeconds: 300 }

  api:
    source: managed
    template: spring-boot
    path: api
    port: 8080
    preview: openapi
    ready: { path: /actuator/health/readiness, timeoutSeconds: 900 }
    contract: { extract: /v3/api-docs }

databases:
  db: { engine: postgres, database: app, user: app }

resources:
  web: { memory: 1g, cpus: 2 }
  api: { memory: 2048m, cpus: 2 }
  db: { memory: 256m }
```

managed/external 서비스, 네트워크 정책, 시크릿, 스냅샷은 [`studio.yaml` 레퍼런스](docs/configuration.md)를 참고하세요.

## 지금 어디까지 왔나

**지원 범위는 좁습니다.** 한 세션에 요청 하나씩, 로컬 CLI 백엔드(Claude Code), 로컬 Docker 샌드박스입니다. 도그푸딩에서 매일 쓰며 고친 경로가 이것입니다. 작업 분해·여러 명 비교, 다른 백엔드 같은 나머지 기능은 **실험**으로 두고 기본 화면에서 숨깁니다(`JANGSEUNG_EXPERIMENTAL=1`로 켭니다). 기능마다 마지막으로 실제 환경에서 확인한 날짜는 [구현 상태](docs/status.md#지원-범위)에 있습니다.

| 알고 싶은 것 | 확인하는 곳 |
|---|---|
| 지금 어디까지 왔는가 | [구현 상태와 일정](docs/status.md) — 영역별 완료 상태, [로드맵](ROADMAP.md) — 마일스톤별 완료 조건·예상과 실제 |
| 무엇을 만들기로 했는가 | GitHub Issue(배경·선택지·완료 조건) |
| 무엇을 바꿨는가 · 왜 그렇게 골랐는가 | GitHub PR 본문과 [설계 결정 기록(ADR)](docs/decisions.md). 길잡이는 [ADR 지도](docs/adr-map.md) |
| 실제로 무엇을 확인했는가 | [검증 기록](docs/verification.md), [실험 기록](docs/experiments.md) |
| 사용자에게 무엇이 나갔는가 | [변경 기록](CHANGELOG.md) |
| 무엇이 아직 열려 있는가 | [트러블슈팅](docs/troubleshooting.md), [검증 기록의 알려진 한계](docs/verification.md#알려진-한계) |

## 한계와 확인하지 못한 것

- 실제 계정으로 확인한 구독 백엔드는 Claude Code·Command Code·Codex입니다. Codex는 2026-10-28에 실제 ChatGPT 구독으로 러너를 돌렸고 E1을 24회 재현했습니다([실측](docs/experiments.md#2026-10-28-codex-실측), [E1-b](docs/experiments.md#2026-10-28-e1-b-codex-재현)). 다만 계정 기본 모델 하나와 SDK 0.157.0으로만 봤고 과제는 이 저장소 예제의 작은 것 4개입니다. OpenCode·Gemini는 로그인 가능한 계정이 없어 실제 모델 호출까지는 확인하지 못했습니다(도구 경계만 주입 프로세스로 확인, [구현 상태](docs/status.md)).
- 터미널 작업대(`studio desk`)와 세션 터미널은 실제 Claude Code로 2026-10-27·30에 돌렸습니다. 새 요청 보내기, 카드와 알림, 게이트 통과와 체크포인트, 라우팅 기록까지 봤습니다([1차](docs/experiments.md#2026-10-27-실제-claude-desk-1차), [2차](docs/experiments.md#2026-10-30-실제-claude-desk-2차)). 권한 대기 문구, 할 일 막대와 남은 시간 추정, 쓰기 범위 밖 쓰기 거절은 보지 못했습니다. 진짜 Codex CLI는 폴더 신뢰 창까지만 열어 봤고 그 너머의 세션은 보지 못했습니다([기록](docs/experiments.md#2026-10-28-codex-터미널)). 작은 busybox 프로젝트로 한 번씩 본 값입니다. 2026-10-22에 넣은 다른 기능의 확인 범위는 [구현 상태](docs/status.md#2026-10-22에-넣은-기능의-실제-확인-범위)에 나눠 적었습니다.
- 백엔드를 Rust로 옮기는 중(ADR-191~199)이라, 옮긴 부분은 옛 TS 구현과의 차등 시험과 실제 Docker·Claude Code 세션으로 확인했지만([구현 상태](docs/status.md#지원)) 화면 확인 러너는 Rust 길로 바꿨지만 단계·첫 화면 글자·로드 예산을 그 길로 돌린 실제 세션 기록은 아직 없습니다(ADR-199 A6c-3). 앞단과 Node가 함께 도는 동안 메모리가 가벼워졌다고 주장하지 않으며 잰 적이 없습니다.
- 실험으로 둔 기능(작업 분해, 여러 명 비교, OpenCode·Gemini 백엔드, Codex 백엔드의 실측 밖 사용 등)은 도그푸딩에서 쓰지 않았습니다. 테스트는 돌지만 실제 환경에서 확인한 날짜가 오래됐거나 없습니다([구현 상태](docs/status.md#지원-범위)).
- API 키를 쓰는 실제 외부 공급자 경로는 자격 증명이 있는 환경에서 아직 돌려 보지 않았습니다.

전체 목록과 각 항목의 조건은 [검증 기록의 알려진 한계](docs/verification.md#알려진-한계)에 있습니다.

## 문서

처음 보는 분은 [핵심 결정 요약](docs/key-decisions.md)부터 읽습니다. ADR 200개의 길잡이는 [ADR 지도](docs/adr-map.md)에 있습니다.

- [문서 안내](docs/README.md)
- [핵심 결정 요약](docs/key-decisions.md)
- [ADR 지도](docs/adr-map.md)
- [로드맵](ROADMAP.md)
- [변경 기록](CHANGELOG.md)
- [구현 상태와 일정](docs/status.md)
- [공구함 — AI에게 코딩을 맡기려고 만든 장치들](docs/toolkit.md)
- [실험 기록](docs/experiments.md)
- [시작하기](docs/getting-started.md)
- [`studio.yaml` 설정](docs/configuration.md)
- [아키텍처](docs/architecture.md)
- [운영](docs/operations.md)
- [실행 정책과 도구 호출 통제](docs/execution-policy.md)
- [검증 기록과 한계](docs/verification.md)
- [설계 결정 기록](docs/decisions.md)
- [트러블슈팅](docs/troubleshooting.md)
- [기여 가이드](CONTRIBUTING.md)
- [에이전트 작업 규칙](AGENTS.md)
- [보안 정책](SECURITY.md)

## 개발

```bash
pnpm install
pnpm test
pnpm typecheck
pnpm --filter @jangseung/studio lint
pnpm --filter @jangseung/studio build
```

기능 변경에는 테스트와 문서 수정을 함께 넣어 주세요. 샌드박스·네트워크·시크릿·인증 경계를 바꾸는 변경은 [보안 정책](SECURITY.md)과 관련 ADR도 확인해야 합니다.

## 라이선스

[MIT 라이선스](LICENSE)로 공개합니다. 사용·수정·배포할 수 있고 저작권 표시와 라이선스 문구를 함께 남기면 됩니다. 소프트웨어는 보증 없이 "있는 그대로" 제공됩니다.
