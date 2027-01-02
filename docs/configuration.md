# `studio.yaml` 설정

`studio.yaml`은 실행 자체를 새 DSL로 대체하지 않습니다. 컨테이너 구성은 `compose.yaml`, API 계약은 OpenAPI에 맡기고, jangseung에 필요한 작업 범위·미리보기·검증·보안 정책만 선언합니다.

## 최상위 구조

```yaml
version: 1
name: orders
compose: compose.yaml
services: {}
databases: {}
resources: {}
network: {}
secrets: {}
workflow: {}
repository: {}
review: {}
guide: {}
models: {}
checkpoints: {}
```

| 필드 | 필수 | 설명 |
|---|---:|---|
| `version` | 예 | 현재 `1`만 지원 |
| `name` | 예 | 소문자로 시작하는 영문·숫자·하이픈 이름 |
| `compose` | 아니요 | compose 파일 경로, 기본 `compose.yaml` |
| `services` | 예 | managed 또는 external 서비스, 최소 1개 |
| `databases` | 아니요 | 체크포인트와 함께 저장할 PostgreSQL |
| `resources` | 아니요 | compose 서비스별 메모리·CPU 상한 |
| `network` | 아니요 | 기본 저장소 외 외부 HTTP(S) 허용 목록 |
| `secrets` | 아니요 | 서버에서 읽어 서비스에 주입할 시크릿 선언 |
| `workflow` | 아니요 | 에이전트 작업 단계·도구·보호 경로·승인 |
| `repository` | 아니요 | 모노레포 하위 프로젝트 처리(`monorepo`, 기본 `false`)와 main 따라잡기(`autoCatchUp`, 기본 `true`, 뒤처진 세션 브랜치를 올리기 전·리뷰 라운드 전에 조용히 따라잡고 충돌하면 건드리지 않음, ADR-076) |
| `review` | 아니요 | PR 자동 리뷰 라운드(ADR-074). `auto`(기본 `true`)와 `maxRounds`(1~3, 기본 2). 절을 적지 않아도 기본값이 채워져 켜져 있습니다. 지적이 심각(blocker·major)할 때만 같은 세션에 고침을 요청하고 다시 리뷰하며, 머지는 사람이 합니다 |
| `guide` | 아니요 | 옛 프로젝트 지침 파일 절(ADR-077). `file`·`maxChars`·`enabled`를 받지만, 지침을 읽어 모델에게 넘기던 코드를 지워 지금은 아무 효과가 없습니다(#1555) |
| `models` | 아니요 | 역할별로 고정할 모델(`review`. `plan`·`execute`는 옛 필드로 지금은 효과가 없음, [아래](#모델-설정-adr-075)) |
| `checkpoints` | 아니요 | 체크포인트 커밋 제목 규칙(`conventionalCommits`, 기본 `true`, [아래](#체크포인트-커밋-제목-adr-080)) |

`deploy` 절은 더는 지원하지 않습니다. 남아 있으면 "`deploy`는 더는 지원하지 않습니다. 이 항목을 지우세요"로 거절합니다(ADR-221).

## managed 서비스

jangseung이 코드를 읽고 바꾸며 샌드박스에서 실행하는 서비스입니다.

```yaml
services:
  api:
    source: managed
    template: spring-boot
    path: api
    port: 8080
    preview: openapi
    ready:
      path: /actuator/health/readiness
      expectStatus: 200
      timeoutSeconds: 900
    contract:
      extract: /v3/api-docs
```

| 필드 | 설명 |
|---|---|
| `template` | 에이전트가 참고할 템플릿 이름 |
| `path` | 프로젝트 루트 기준 서비스 폴더 |
| `port` | 컨테이너 내부 포트 |
| `preview` | `browser`, `openapi`, `logs` 중 하나 |
| `ready` | 재시작 후 준비 완료를 판정할 HTTP 요청 |
| `contract.extract` | 실행 중인 서비스에서 OpenAPI를 읽을 경로 |
| `contract.propertyChecks` | 그 문서로 만든 속성 시험(알림 전용, 기본 꺼짐). 아래 "속성 시험" 참고 |
| `snapshots` | 입력 파일 해시로 재사용할 compose 볼륨 |
| `systemPackages` | 생성 Dockerfile이 빌드 때 설치할 OS 패키지 |
| `includes` | 서비스 폴더 밖이지만 같은 빌드에 포함되는 경로(프로젝트 루트 기준) |

`ready.path`와 `contract.extract`는 `/`로 시작해야 하며 `//`로 시작할 수 없습니다.

### 속성 시험(알림 전용)

`contract.extract`가 있는 서비스에서 켭니다. 게이트가 선언한 검사를 모두 돌린 뒤, 그 서비스의 OpenAPI 문서에서 **GET 연산만** 골라 경로·쿼리 매개변수를 스키마에 맞게 만들어 보내고, 5xx 응답과 문서의 응답 스키마(`application/json`)와 형이 다른 응답을 알립니다. **통과·실패 판정은 바꾸지 않습니다.** 알림은 게이트 기록의 `property-check: <서비스>` 항목(항상 통과)과 체크포인트 본문의 확인 요약에 남습니다.

    services:
      api:
        contract:
          extract: /openapi.json
          propertyChecks:
            enabled: true      # 기본 꺼짐. 이 필드만 있으면 아래는 기본값
            maxOperations: 20  # 1~100, 기본 20. 한 번에 볼 GET 연산 수
            maxRequests: 50    # 1~500, 기본 50
            timeoutMs: 30000   # 1000~300000, 기본 30000. 요청 사이에 확인합니다
            seed: 1            # 0 이상 정수, 기본 1. 같은 문서·같은 시드면 같은 요청입니다

- 보내는 것은 세션 서비스의 출처(서비스 주소)로 보내는 GET뿐입니다. POST·PUT·PATCH·DELETE는 보내지 않습니다.
- 다루지 못하는 연산은 건너뛰고 알림에 이유별 개수를 적습니다: 보안 요구(인증), 필수 헤더·쿠키 매개변수, 본문을 요구하는 GET, 문서 밖 `$ref`·순환 `$ref`, 깊은 `oneOf`, 단순하지 않은 `pattern`, 객체 매개변수.
- 상한(연산 수·요청 수·시간)에 걸리면 알림에 "끝까지 보지 못함(상한)"과 못 본 만큼을 적습니다. 요청이 연속 3번 실패하면 멈추고 그렇게 적습니다.
- 4xx는 알림이 아닙니다(서버가 입력을 검증한 것일 수 있습니다). 문서에 없는 4xx는 개수만 적습니다.
- OpenAPI 3.x 문서만 읽습니다. Swagger 2.0은 "확인하지 못함"으로 적습니다.

### 시스템 패키지

샌드박스는 실행 중에는 egress 허용 목록 밖의 호스트(패키지 저장소 등)를 막으므로, 서비스 컨테이너 안에서 직접 돌리는 `apt-get install`은 항상 실패합니다(도그푸딩 마찰 113). 숏폼 변환에 ffmpeg가 필요한 것처럼 OS 패키지가 필요하면 서비스에 선언하세요.

```yaml
services:
  commerce:
    source: managed
    template: spring-boot
    path: commerce
    port: 8080
    preview: openapi
    systemPackages: [ffmpeg]
```

"생성 파일 다시 만들기"(ADR-101)나 세션 재시작이 생성 Dockerfile(Dockerfile.b-studio)의 `FROM` 줄 바로 뒤에 설치 명령을 넣습니다. `docker build`는 egress 허용 목록이 적용되는 샌드박스 네트워크가 아니라 호스트 Docker 데몬이 보는 네트워크로 돌기 때문에 빌드 때는 설치할 수 있습니다(런타임 격리는 그대로입니다). 이름은 영문 소문자·숫자로 시작하고 그 뒤로 영문 소문자·숫자·`.`·`+`·`-`만 받습니다(최대 20개). 베이스 이미지가 Debian·Ubuntu(apt) 또는 Alpine(apk) 계열이 아니면 그 자리에서 오류를 냅니다(ADR-137).

### 서비스 폴더 밖 경로 (`includes`)

Gradle 멀티 모듈처럼 서비스 폴더(`path`) 밖에 있지만 같은 빌드에 포함되는 경로가 있으면 선언하세요(도그푸딩 마찰 119). 예를 들어 `commerce/settings.gradle`이 `include(':media')`로 서비스 폴더 밖 형제 폴더(`../media`)를 서브모듈로 포함하면, `media/`의 변경도 commerce 서비스와 같이 재시작·게이트 재확인 대상이 되어야 합니다.

```yaml
services:
  commerce:
    source: managed
    template: spring-boot
    path: commerce
    port: 8080
    preview: openapi
    includes: [media]
```

폴더 열기 감지가 `settings.gradle(.kts)`의 `include`+`projectDir` 오버라이드, Maven `pom.xml`의 `<modules>`를 읽어 서비스 폴더 밖을 가리키는 서브모듈만 자동으로 채웁니다(폴더 안을 가리키면 이미 `path`로 잡히므로 넣지 않습니다). 감지가 놓친 경로는 직접 추가해도 됩니다. 두 서비스가 같은 경로를 선언하면(공유 라이브러리 폴더 등) 그 경로가 바뀌었을 때 둘 다 재시작 대상이 됩니다(ADR-139).

### 스냅샷

설치 결과나 빌드 도구 상태를 다른 세션의 출발점으로 재사용할 수 있습니다. 실제 전체 기동 시간이 줄어드는지 측정한 볼륨에만 사용하세요.

```yaml
snapshots:
  - volume: api-gradle-project
    key:
      - build.gradle
      - settings.gradle
      - gradle.properties
      - gradle/wrapper/gradle-wrapper.properties
```

## external 서비스

이미 운영 중인 API를 코드 생성 대상이 아닌 정책 프록시 대상으로 등록합니다.

```yaml
services:
  customers:
    source: external
    baseUrl: https://customers.internal.example.com
    preview: openapi
    contract:
      url: https://customers.internal.example.com/openapi.json
    policy:
      allow:
        - callers: [api, studio]
          methods: [GET]
          paths: [/api/customers/**]
      mask: [residentNumber, phone]
      maskPatterns: [email, card]
      auth:
        header: Authorization
        secret: CUSTOMERS_TOKEN
        prefix: "Bearer "
```

`allow`를 생략하면 모든 호출자에게 `GET`과 `HEAD`만 허용합니다. `*`는 경로 한 구간, `**`는 여러 구간과 일치합니다. 경로에 인코딩된 구분자(`%2f`, `%5c`, `%25`)나 `;`(`%3b`)가 든 요청은 `allow`와 상관없이 거부합니다. `mask`는 JSON 필드 이름을, `maskPatterns`는 자유 텍스트 안의 전화번호·이메일·주민등록번호·카드번호 형태를 가립니다.

## 데이터베이스 체크포인트

```yaml
databases:
  db:
    engine: postgres
    database: app
    user: app
```

키는 `compose.yaml`의 서비스 이름과 같아야 합니다. 현재 PostgreSQL만 지원하며, 지정한 사용자는 복원 과정에서 데이터베이스를 다시 만들 권한이 있어야 합니다.

## 자원 한도

```yaml
resources:
  web: { memory: 1g, cpus: 2 }
  api: { memory: 1536m, cpus: 2 }
  db: { memory: 256m }
```

`memory`는 `512m`, `1.5g` 같은 Docker 표기를 사용합니다. `cpus`는 0보다 크고 64 이하여야 합니다.

## 외부 네트워크

샌드박스는 기본 패키지 저장소 외의 외부 통신을 차단합니다. 추가 호스트는 명시적으로 허용합니다.

```yaml
network:
  egress:
    - api.slack.com
    - "*.internal-mirror.example.com"
    - host: detectportal.firefox.com
      methods: [GET]
      paths: [/success.txt]
```

문자열 규칙은 해당 호스트의 HTTP(S)를 허용합니다. 객체 규칙은 평문 HTTP 요청의 메서드와 경로까지 제한합니다. 객체 규칙으로 판정하는 요청은 경로에 인코딩된 구분자(`%2f`, `%5c`, `%25`)나 `;`(`%3b`)가 들면 거부합니다. IP 주소는 허용 목록에 쓸 수 없습니다.

## 시크릿

```yaml
secrets:
  PAYMENT_API_KEY:
    services: [api]
    description: 결제 대행사 테스트 키
  CUSTOMERS_TOKEN:
    services: []
    description: external API 인증 전용
```

값은 `studio.yaml`에 적지 않습니다. 서버의 같은 이름 환경 변수, `JANGSEUNG_SECRET_<NAME>`, 또는 `JANGSEUNG_SECRETS_FILE`이 가리키는 파일에서 읽습니다. external API 인증에만 쓰는 값은 `services`를 비워 edge에만 전달하세요.

## 기능 켜고 끄기

desk 설정 화면(`Ctrl-b g`)의 `기능` 탭에서 켜고 끕니다(ADR-383). 고른 값은 `~/.config/jangseung/desk.json`의 `features`에 남습니다.

| 기능 | `features`의 이름 | 정하는 환경 변수 | 기본값(`jangseung` / `jangseung launch`) | 언제 적용되나 |
|---|---|---|---|---|
| 작업 나누기(`Ctrl-b t`) | `plans` | `JANGSEUNG_EXPERIMENTAL` | 켜짐 / 꺼짐 | 바로 |
| 여러 AI 비교(`Ctrl-b f`) | `compare` | `JANGSEUNG_EXPERIMENTAL` | 켜짐 / 꺼짐 | 바로 |
| Codex | `codex` | `JANGSEUNG_BACKENDS` | 켜짐 / 꺼짐 | 스튜디오를 다시 띄운 뒤 |
| 멈춤 깨우기 | `stallNudge` | `JANGSEUNG_TERMINAL_STALL_NUDGE` | 꺼짐 / 꺼짐 | 스튜디오를 다시 띄운 뒤 |

```json
{ "features": { "compare": false, "stallNudge": true } }
```

- **환경 변수를 적었으면 그 값이 이깁니다.** 탭에는 `환경 변수 JANGSEUNG_BACKENDS에서 정함`처럼 보이고 여기서 바꾸지 못합니다. 스튜디오를 띄울 때 적은 것과 desk를 열 때 적은 것을 모두 봅니다.
- 다시 띄워야 하는 기능은 고른 값과 지금 값이 다르면 `다시 띄우면 적용 · 지금 켜짐`으로 보입니다. `jangseung stop` 뒤 `jangseung`으로 다시 띄웁니다.
- 작업 나누기와 여러 AI 비교는 desk의 화면을 여닫을 뿐입니다. 서버의 `JANGSEUNG_EXPERIMENTAL`은 바꾸지 않으므로 컨테이너 방식 세션 터미널 같은 다른 실험 기능은 켜지지 않습니다.
- `desk.json`이 깨졌으면 기본값을 쓰고 까닭을 탭과 시작할 때의 알림에 보입니다. 그 상태에서 설정을 바꾸면 깨진 파일을 `desk.json.broken`으로 옮기고 새로 씁니다.
- **이 표에 없는 이름은 `features`에 적어도 무시하고 알립니다.** 검사(게이트), 쓰기 범위, 보호 경로는 `studio.yaml`에서, 인증과 네트워크는 서버의 환경 변수로 정합니다.
- 옛 판이 띄웠거나 직접 띄운 스튜디오에는 켠 기능의 기록이 없습니다. 이때는 그 서버의 값을 쓰고, 고른 값은 다시 띄운 뒤부터 적용됩니다. `--url`로 붙은 다른 컴퓨터의 스튜디오는 늘 그 서버의 값입니다.

### 앞글쇠 동안 영문으로 (`prefixAscii`)

desk 설정 화면의 `키·알림` 탭에서 「앞글쇠 영문」을 켜거나 `desk.json`에 적습니다. 기본은 꺼짐이고 macOS에서만 됩니다(ADR-384).

```json
{ "prefixAscii": true }
```

- 앞글쇠를 누르면 지금 입력 소스를 기억하고 영문으로 바꾸고, 명령이 끝나면 되돌립니다. desk를 나가거나 오류·SIGTERM·SIGHUP으로 끝나도 되돌립니다. 강제 종료(SIGKILL)에서는 되돌리지 못합니다.
- 그사이 직접 다른 입력 소스를 골랐으면 그것을 둡니다.
- 바뀌는 것은 desk를 띄운 컴퓨터의 입력 소스입니다. `--url`로 원격 스튜디오에 붙어도 됩니다. SSH로 들어간 컴퓨터에서 띄운 desk에서는 꺼집니다.
- 쓸 수 없으면 까닭을 한 번 알리고 그 desk에서만 끕니다.
- 끈 채로도 한글 글쇠는 그 자리의 영문 명령으로 읽습니다. 이때 `Shift`를 함께 누르는 명령(`N` `X` `D` 등)은 한글 상태에서 소문자와 구분되지 않습니다. 대문자로 읽히는 것은 쌍자음과 `ㅒ` `ㅖ`(`Q` `W` `E` `R` `T` `O` `P`)뿐입니다.

## 실험 기능 (`JANGSEUNG_EXPERIMENTAL`)

지원 범위(단일 세션, 로컬 CLI 백엔드, 로컬 Docker, desk와 이 컴퓨터 방식 세션 터미널) 밖의 기능은 기본 화면에서 숨깁니다(ADR-166, [구현 상태의 지원 범위](status.md#지원-범위)). 스튜디오를 띄울 때 환경 변수로 켭니다.

```bash
JANGSEUNG_EXPERIMENTAL=1 pnpm studio launch
```

- 세션 터미널(아래)과 터미널 작업대는 개인 PC 모드면 이 값 없이 됩니다(이 컴퓨터 방식, ADR-200). 컨테이너 방식 세션 터미널만 이 값을 켜야 열립니다. `pnpm studio`(명령 없이)는 새로 띄울 때 이 값을 켭니다(desk의 실험 화면이 보이도록).
- 끄면 desk의 작업 나누기(`Ctrl-b t`)·여러 AI 비교(`Ctrl-b f`)가 열리지 않고 꺼져 있다는 알림만 보입니다. desk는 시작할 때 `/api/health`의 `experimental`로 이 값을 읽습니다. 이 값을 적지 않고 띄웠으면 두 화면은 [기능 탭](#기능-켜고-끄기)에서 따로 켜고 끕니다.
- **숨기는 것이지 막는 것이 아닙니다.** 여러 AI 비교·작업 분해의 API, 벤치, E2E는 켜지 않아도 그대로 동작합니다.
- 다른 백엔드(`JANGSEUNG_BACKENDS`)는 자기 환경 변수로 고르는 것이라 이 값과 무관합니다. 그 값을 직접 넣었다면 이미 고른 것으로 봅니다.
- 켜는 값은 `1`·`true`·`on`이고, 그 밖의 값을 적으면 끈 것입니다. 스튜디오를 다시 띄워야 바뀝니다.

## 세션 터미널

세션마다 에이전트 CLI를 터미널로 직접 씁니다(ADR-169, ADR-170, ADR-172, ADR-173). 화면은 터미널 작업대 desk의 칸입니다(ADR-186). 개인 PC 모드에서 됩니다(인증을 켠 서버 방식은 운영자가 켜는 실험, 아래 "인증을 켠 서버 방식에서 열기"). **기본은 이 컴퓨터에 깔린 CLI를 그대로 띄우는 방식이고(지원, 실험 기능 없이 열림), 컨테이너 안에서 열려면 `JANGSEUNG_TERMINAL=container`와 `JANGSEUNG_EXPERIMENTAL=1`로 띄웁니다(실험).**

```bash
pnpm studio      # 스튜디오를 띄우고(실험 기능도 켬) desk를 연다
```

- desk의 칸 머리와 카드에 마지막 요청의 상태(작업 중, 검증 중, 통과, 실패)와 체크포인트 수가 보입니다. 검증이 왜 실패했는지, 되돌린 변경, 올리기 결과는 세션 자세히(`Ctrl-b i`)에서 봅니다.
- **칸에 세션을 열면 이 컴퓨터의 CLI가 세션의 작업 복사본에서 시작됩니다.** 로그인·설정·플러그인은 평소 쓰던 그대로입니다(ADR-173). 컨테이너 방식으로 띄웠으면 세션의 에이전트 컨테이너가 뜨고 그 안에서 `claude`가 시작됩니다(처음이면 약 20초 동안 설치합니다).
- **인증 없는 서버는 상태 확인 말고는 모든 요청이 로컬 토큰을 든 손님만 씁니다**(터미널 통로만이 아닙니다, ADR-252). 스튜디오가 시작할 때 `~/.cache/jangseung/launch/local-token`(이 사용자만 읽게 0600)을 만들고, desk가 그 파일을 읽어 쿠키로 싣습니다(Jupyter와 같은 방식). 스튜디오를 다시 띄우면 새로 만들어집니다. 브라우저로 토큰을 바꾸는 페이지는 없습니다.
- 요구사항 화면의 "이 요구사항으로 작업" 같은 글은 **터미널의 입력 줄에 붙여 넣습니다.** 보내지는 않습니다. 보고 고친 뒤 Enter를 누르세요.
- **읽기만 요청**: 요청 글을 `[읽기만]`으로 시작하면 그 요청에서는 파일을 바꾸거나 명령을 돌리는 도구(Write·Edit·Bash·jangseung 도구)를 모두 거절합니다. 부탁이 아니라 훅이 막습니다. 한 요청 안에서는 도중에 풀리지 않습니다. 바꾸려면 그 요청이 끝난 뒤 표시 없이 새로 요청하세요.
- 요청은 터미널로만 보냅니다. 터미널을 쓸 수 없는 서버(서버 모드에서 스위치를 켜지 않았거나, 실험 기능 없이 컨테이너 방식)는 첫 요청·Fleet·작업 분해·AI 리뷰 고침을 까닭을 적어 거절합니다(채팅식으로 돌아가지 않습니다). 채팅식 요청 경로(`POST /api/sessions/<id>/messages`)는 지웠습니다(ADR-251).
- **로그인은 그 터미널에서 직접 합니다.** 이 컴퓨터 방식이면 이 컴퓨터의 로그인과 전역 설정을 그대로 씁니다. 컨테이너 방식이면 프로젝트마다 한 번 로그인하고, 이 컴퓨터의 로그인·전역 설정은 컨테이너에 따라오지 않습니다.
- 컨테이너 방식에서 컨테이너가 보이는 것은 세션의 작업 복사본(`/workspace`)뿐입니다. `.git`은 읽기 전용이고, 이 컴퓨터의 다른 파일은 보이지 않습니다. 이 컴퓨터 방식은 아래 "이 컴퓨터의 CLI로 열기"를 보세요.
- 터미널은 desk를 닫아도 살아 있고, 다시 열면 최근 출력부터 이어집니다. 세션을 멈추면 함께 닫힙니다(컨테이너 방식의 로그인은 남습니다).
- 스튜디오를 다시 띄우면 터미널과 CLI는 끝납니다. 이 컴퓨터 방식이면 다시 열 때 지난 CLI 대화를 이어 붙입니다(claude `--resume`, codex `resume`, ADR-185). 세션을 멈췄다가 이어서 작업한 뒤에도 같습니다. 같은 스튜디오에서 CLI를 끝내고 다시 열면 새 대화로 뜹니다. 이어 붙이지 못하면 터미널에 그렇다고 알리고, 그때는 CLI 이름을 쳐서 새로 시작합니다.
- 개인 PC 모드에서는 이 컴퓨터의 주소(`127.0.0.1`·`localhost`)로 온 요청에서만 됩니다. 인증을 켠 서버 방식에서 운영자가 터미널을 켜 둔 경우만 예외입니다(아래).

**터미널에 친 요청은 검증을 지나야 체크포인트가 됩니다.**

| 언제 | jangseung이 하는 일 |
|---|---|
| 요청을 보냈을 때 | 실행 한 건을 엽니다. API로 보낸 요청이 도는 중이면 막고 그 사유를 터미널에 보입니다 |
| 파일을 바꿀 수 있는 도구를 쓰기 직전 | 샌드박스를 켜고 변경 전 기준을 잡을 때까지 기다리게 합니다. 읽기 도구는 그냥 지나갑니다 |
| 턴이 끝났을 때 | 검증 게이트를 돌립니다. 통과하면 체크포인트를 남기고 터미널에 `Stop says: [jangseung] 검증 통과 — 체크포인트 …`가 찍힙니다. 실패하면 결과가 에이전트에게 돌아가 이어서 고칩니다 |

- **끝내 통과하지 못하면 변경을 되돌립니다.** API로 보낸 요청과 같습니다. 재시도 상한(3번)을 넘거나, 취소하거나, 검증이 끝나기 전에 CLI를 끝내면 이번 요청의 변경이 마지막 체크포인트로 돌아갑니다. 보관본이 남아 되살릴 수 있고, CLI에는 다음 요청 때 되돌렸다는 사실을 알립니다. 샌드박스·도커 쪽 문제로 검증하지 못한 경우는 되돌리지 않습니다.
- 서비스의 빌드·테스트는 터미널의 셸이 아니라 jangseung 도구(`mcp__b-studio__run_in_service`)로 서비스 컨테이너에서 돕니다. 이 컴퓨터 방식에서도 마찬가지입니다. CLI는 대화를 시작할 때 이 안내를 받습니다.
- 파일을 바꾸지 않은 턴은 검증 없이 끝나고 샌드박스도 켜지 않습니다.
- 실행을 취소하면 CLI에 Esc를 보내고 변경을 되돌립니다. Esc로 직접 끊은 요청은 다음 요청을 보내거나(같은 요청에 이어집니다) CLI를 끝낼 때까지 열려 있고, 그동안 API는 요청을 받지 않습니다.
- 터미널의 요청에는 호환 깨짐 허용·가볍게 확인 같은 옵션이 없습니다.
- 터미널 실행의 토큰은 CLI의 텔레메트리로 세어(ADR-176) API로 보낸 요청과 같은 한도에 들어갑니다: 세션 토큰 한도(`JANGSEUNG_SESSION_TOKEN_LIMIT`)와 사람별 예산을 넘으면 그 요청을 멈추고 되돌리며 다음 요청을 받지 않습니다. 턴 상한은 studio.yaml의 `workflow.maxTurns`를 쓰고, 터미널에서는 한 요청의 모델 호출 수로 셉니다. 상한에 닿으면 그 뒤 쓰기 도구를 거절하고, 검증을 통과하면 "턴 상한에서 멈춤"으로 체크포인트를 남깁니다. 터미널 실행에는 실행기 기본 상한(60)이 없습니다(사람이 모는 터미널이라 `workflow.maxTurns`를 정했을 때만 겁니다).
- 요청이 120초(`JANGSEUNG_TERMINAL_STALL_SECONDS`, 초) 넘게 움직임이 없으면 세션 기록과 터미널에 한 번 알립니다. 멈추거나 되돌리지 않고, 다시 움직인 뒤 또 멈추면 다시 알립니다.
- 정체를 알리기만 하지 않고 한 번 깨우려면 `JANGSEUNG_TERMINAL_STALL_NUDGE=1`(기본 꺼짐)로 켭니다. 켜면 정체 시간을 넘길 때 CLI 입력창에 "멈춘 것 같습니다. 진행 상황을 확인하고 이어서 하거나, 막혔으면 이유를 알려 주세요."를 붙여 넣고 Enter를 보냅니다. 한 실행에 보내는 수는 `JANGSEUNG_TERMINAL_STALL_NUDGE_MAX`(기본 1, 1~5)이고 실행마다 새로 셉니다. 보낸 뒤에도 정체 시간만큼 더 멈춰 있으면 지금처럼 알리기만 합니다. CLI가 입력창에 있다는 신호(입력 대기 알림)가 마지막 사건일 때만 보냅니다. 보내기 직전에 터미널 화면에서 Claude 입력창이 보이고 비어 있음을 확인할 수 있어야 하므로 지금은 이 컴퓨터 방식의 Claude Code에서만 보내고, 다른 CLI·컨테이너 방식은 알리기만 합니다. 도구가 도는 중이거나 권한 요청·질문이 떠 있거나 신호를 모르거나 열린 요청이 없거나 터미널에 CLI가 떠 있지 않으면 보내지 않고 알리기만 합니다. 값이 틀리면 요청을 열 때 오류로 알립니다. studio.yaml이 아니라 환경 변수에 둡니다: 정체 시간(`JANGSEUNG_TERMINAL_STALL_SECONDS`)과 같은 실행 환경의 설정이고, 프로젝트 파일을 공유받는 사람이 자기 몰래 켜지 않게 합니다.
- 사용 한도에 걸린 요청은 실패로 닫고 바꾼 파일을 되돌립니다. 되돌리지 않고 Claude Code가 스스로 이어 가기를 기다리려면 스튜디오를 띄울 때 `JANGSEUNG_TERMINAL_LIMIT_WAIT=1`(기본 꺼짐)을 적습니다(ADR-385). 이어 가면 같은 요청으로 계속하고 시도를 쓰지 않습니다. 이어 가는 것은 CLI의 기능이라 Claude Code 2.1.234부터 되고, CLI의 설정 `autoContinueAtUsageLimit`을 껐으면 기다리지 않고 닫습니다.
  - CLI가 끝나거나, 이어 가지 않는다고 알리거나, 기다린 시간이 모두 6시간을 넘으면 실패로 닫고 되돌립니다. 시간은 `JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS`(1~24)로 바꿉니다. 그 전에 그만두려면 요청을 취소합니다.
  - 작업 나누기와 작업 명세의 작업은 기다린 시간도 30분 상한에 들어갑니다. 넘으면 되돌리고 실패하며, 명세는 `jangseung plan resume`으로 그 작업부터 잇습니다.
  - 다른 오류와 다른 CLI는 기다리지 않습니다. 시험용 Rust 엔진은 이 설정을 읽지 않습니다. 값이 틀리면 요청을 열 때 오류로 알립니다.
  - 진짜 사용 한도에서는 아직 확인하지 않았습니다.

**알아 둘 것**

- 컨테이너 방식에서는 컨테이너가 이 컴퓨터의 루프백 주소(`host.docker.internal`)에 닿아야 열립니다. macOS의 Docker Desktop에서 확인했습니다. 닿지 못하는 환경(리눅스 도커 엔진의 기본 구성)에서는 터미널이 열리지 않고 사유를 알립니다.
- 컨테이너 방식에서는 훅과 jangseung 도구의 설정을 컨테이너의 `/etc/claude-code`에 읽기 전용으로 붙입니다. 터미널의 CLI에는 다른 MCP 서버를 더할 수 없습니다.
- 컨테이너 방식에서 그 설정(주소와 토큰 포함)은 호스트의 `~/.cache/jangseung/agent-gateway/<샌드박스 id>/`에 이 사용자만 읽게 놓이고, 세션을 멈추면 지워집니다. 스튜디오를 끄거나 다시 띄울 때도 에이전트 컨테이너와 이 설정을 치웁니다. 자리를 바꾸려면 `JANGSEUNG_AGENT_GATEWAY_DIR`.
- 컨테이너 방식에서는 컨테이너의 나가는 통신을 막지 않습니다(CLI가 모델에 닿아야 합니다). 믿지 않는 프로젝트에서는 쓰지 마세요.
- 이 컴퓨터 방식에서는 관문 설정을 `~/.cache/jangseung/agent-gateway/<샌드박스 id>/`에 이 사용자만 읽게 놓고, 세션을 멈추면 지웁니다.
- 붙여 넣는 글에서는 제어 문자를 지웁니다. 남이 쓴 글(이슈 본문, 리뷰 지적)이 터미널의 키 입력이 되기 때문입니다. 글의 내용은 그대로 들어가므로 보내기 전에 읽으세요.
- 컨테이너 방식에서 로그인을 지우려면 `docker volume rm b-studio-agent-home-<프로젝트 id>`.

- desk의 카드와 칸 머리에 세션의 **토큰 · 비용**이 보입니다(ADR-176). CLI의 공식 텔레메트리를 세션의 관문(이 컴퓨터의 127.0.0.1)이 받아 셉니다. 요청 글과 도구 내용은 보내지 않게 둡니다. 같은 숫자가 토큰 보고서에도 실행별로 들어갑니다.

- **여러 세션을 나란히**: desk가 세션 터미널을 터미널 하나에 1·2·4칸으로 띄웁니다(ADR-183). 키와 화면은 [시작하기의 터미널 작업대](getting-started.md#터미널-작업대studio-desk)에 있습니다.

- **작업 카드**(서버, ADR-178): `POST /api/task-plans`에 `{ projectId, cards: [{ title, request, paths, doneCommand?, doneService? }] }`를 보내면 카드를 레인으로 묶어 레인마다 세션 터미널에서 돌립니다. 쓰기 범위가 겹치는 카드는 한 레인에서 순서대로, 겹치지 않으면 동시에 돕니다(동시 레인은 `JANGSEUNG_MAX_LANES`, 기본 3). 카드의 경로 밖 쓰기는 막히고, `doneCommand`는 그 카드 동안만 게이트의 테스트로 돌며 통과해야 끝납니다. 레인마다 CLI가 폴더 신뢰를 처음 한 번 묻습니다 — 그 칸에서 고르세요.
- 완료 명령은 고른 서비스 컨테이너의 작업 폴더에서 돕니다. 실행한 계획은 desk의 작업 나누기 화면(`Ctrl-b t`)에서 레인 카드로 보고, 레인 칸을 나란히 엽니다.

### 작업 명세 파일 (실험)

작업을 저장소의 YAML 파일에 적어 두고 그대로 돌립니다(ADR-382). 파일 이름과 자리는 자유지만 `studio.yaml`이 있는 프로젝트 폴더 안이어야 합니다. 예시는 [`examples/orders/plans/shipping-fee.yaml`](../examples/orders/plans/shipping-fee.yaml), 돌리는 법은 [시작하기](getting-started.md#작업-명세-파일로-돌리기)에 있습니다.

키는 둘로 갈립니다. **강제함**은 지키지 않으면 그 작업이 통과하지 못합니다. **전하기만 함**은 요청 글에 실릴 뿐이고 실행기가 확인하지 못합니다. `jangseung plan check`·`plan status`와 desk도 같은 둘로 나눠 보입니다.

| 키 | 기본 | 뜻 | |
|---|---|---|---|
| `version` | 필수 | `1` | 강제함 |
| `id` | 필수 | 명세 이름 | 강제함 |
| `contracts[].path` | 없음 | 아무 작업도 고치지 못하는 파일(16개, 하나에 4MiB까지). 시작할 때 checksum을 재고, 작업이 끝났다고 할 때마다 그리고 합친 결과에서 다시 견준다 | 강제함 |
| `tasks[].id` | 필수 | 작업 이름 | 강제함 |
| `tasks[].blocked_by` | 없음 | 확인된 뒤에야 시작할 수 있는 작업들. 이어진 작업은 한 세션에서 차례로 돈다 | 강제함 |
| `tasks[].allowed_paths` | 필수 | 고쳐도 되는 파일이나 폴더(8개까지, 와일드카드 안 됨). 나란히 도는 작업끼리 겹치면 시작하지 않는다 | 강제함 |
| `tasks[].expected_files` | 없음 | 끝났을 때 있고 비어 있지 않아야 하며 체크포인트에도 들어야 하는 파일(`.gitignore`에 든 파일은 안 된다). `done_command`가 없으면 이번 작업에서 바뀌기도 해야 한다 | 강제함 |
| `tasks[].done_command` | 없음 | 종료 코드 0이어야 하는 명령 한 줄. 서비스 컨테이너에서 게이트가 돌린다 | 강제함 |
| `tasks[].done_service` | 첫 관리형 서비스 | `done_command`를 돌릴 서비스 | 강제함 |
| `tasks[].max_attempts` | 3 | 끝났다고 했지만 확인하지 못한 횟수의 상한(1~10). 닿으면 멈추고 사람을 부른다 | 강제함 |
| `tasks[].needs_approval` | `false` | 시작하기 전에 사람의 허락을 기다린다 | 강제함 |
| `tasks[].backend` | 서버 기본 | 이 작업을 돌릴 AI(`claude-code`, `codex`, `commandcode`, `opencode`, `gemini` 가운데 이 서버가 터미널로 띄울 수 있는 것). 한 세션에서 이어 도는 작업끼리는 같아야 한다 | 강제함 |
| `tasks[].model` | 그 CLI의 기본 | CLI를 띄울 때 넘기는 모델 이름. 그 이름이 있는지는 CLI가 본다 | 강제함 |
| `tasks[].title` | 필수 | 작업의 제목(80자) | 전하기만 함 |
| `tasks[].body` | 필수 | 무엇을 만드는가(4000자) | 전하기만 함 |
| `tasks[].tell.context` | 없음 | 먼저 읽을 파일. 있는지는 시작할 때 보지만, 읽었는지는 모른다 | 전하기만 함 |
| `tasks[].tell.steps` | 없음 | 어떤 차례로 할지 | 전하기만 함 |
| `tasks[].tell.avoid` | 없음 | 하지 않기를 바라는 것 | 전하기만 함 |

- `expected_files`와 `done_command` 중 하나는 꼭 있어야 합니다. 모르는 키는 오류입니다.
- 명령을 못 쓰게 막으려면 `tell.avoid`가 아니라 `studio.yaml`의 `workflow.deniedCommands`에 적습니다. `studio.yaml`의 게이트 단계(테스트, 화면 확인 등)는 작업마다, 그리고 합친 결과에서도 그대로 돕니다.
- 명세 내용과 계약 파일의 checksum은 시작할 때 붙잡습니다. 도는 동안 파일을 고쳐도 지금 도는 계획은 바뀌지 않습니다. 고친 내용으로 돌리려면 새로 시작합니다.
- 계약 파일은 커밋해 두어야 합니다. 작업 복사본은 커밋된 내용에서 만들어지므로, 커밋하지 않은 변경이 있으면 에이전트를 부르기 전에 멈춥니다.
- 작업은 6개, 나란히 도는 레인은 3개까지입니다(스튜디오를 띄울 때의 `JANGSEUNG_MAX_PLAN_TASKS`·`JANGSEUNG_MAX_LANES`로 바꿉니다). `plan check`는 그 명령을 친 셸의 같은 변수로 봅니다.

### 인증을 켠 서버 방식에서 열기 (운영자 스위치, 실험)

인증을 켠 서버(`JANGSEUNG_AUTH=token` 또는 `proxy`)의 세션 터미널은 **운영자가 따로 켜야** 열립니다. 실제 환경에서 재 본 기록이 아직 없어서(ADR-245) 기본은 꺼짐입니다. 세 값이 모두 맞을 때만 열리고, 하나라도 틀리면 까닭을 적어 거절합니다(채팅식으로 돌아가지 않습니다).

```bash
JANGSEUNG_AUTH=token … \
JANGSEUNG_SERVER_TERMINAL=1 \
JANGSEUNG_TERMINAL=container \
JANGSEUNG_EXPERIMENTAL=1 \
pnpm studio launch
```

| 변수 | 값 | 뜻 |
|---|---|---|
| `JANGSEUNG_SERVER_TERMINAL` | 정확히 `1` | 서버 방식 세션 터미널을 켠다(`true`·`yes`는 켜지 않습니다). 인증을 끈 개인 PC는 이 값을 보지 않습니다 |
| `JANGSEUNG_TERMINAL` | `container`(비워 두면 닫힘) | 서버 방식은 세션의 컨테이너 안에서만 돕니다. 이 컴퓨터 방식(`host`)은 서버 방식에서 열리지 않습니다 |
| `JANGSEUNG_EXPERIMENTAL` | `1` | 컨테이너 방식은 실험입니다 |

- **로그인은 사람마다 컨테이너 안에서** 합니다(구독 로그인). 홈 볼륨은 사용자 × 프로젝트마다 따로 이름 `b-studio-agent-uhome-<사용자 id의 해시 32자>-<프로젝트>`입니다(ADR-231).
- **관리자는 남의 터미널을 보고 닫기만** 합니다. 입력·크기·열기·확인 선언 변경 허용에 더해 AI 리뷰 돌리기·실행 중단·진행 중 지시·모델 바꾸기·체크포인트 되돌리기·이어서 작업·서비스 선택·탐색형 QA도 만든 사람만 합니다. 호환 깨짐·확인 선언 변경 허용과 리뷰 지적 닫기는 서버 방식이면 터미널을 켜지 않았어도 만든 사람만 합니다.
- 사용자는 서버의 주소(이 컴퓨터가 아닌 주소)로도 터미널 API에 붙을 수 있고, 그 근거는 로그인입니다(`POST /api/auth/login`의 쿠키). **desk는 아직 원격 서버에 로그인해 붙지 못합니다**(`127.0.0.1`과 로컬 토큰만 압니다).
- 컨테이너는 Claude Code(홈 볼륨에 설치)와 Codex(에이전트 이미지)를 띄웁니다. **API 모드(자체 CLI)는 운영자가 아래 "API 모드용 모델 프록시"를 설정했을 때만** 컨테이너에서 띄웁니다. 설정이 없으면 까닭(빠진 변수)을 적어 거절합니다. 모델 키는 컨테이너 어디에도 두지 않습니다.
- **에이전트 이미지는 운영자가 한 번 만듭니다**(Codex와 API 모드가 함께 씁니다): `pnpm agent-image:build`(`packages/sandbox/agent-image/Dockerfile`, 이름 `b-studio-agent-codex:2`). 없으면 Codex·API 모드 세션 터미널이 만드는 명령을 알리며 열리지 않습니다. 이름의 숫자가 1에서 2로 올랐으니 이전 판만 만들어 둔 서버는 다시 만드세요. 빌드는 자체 CLI 번들(esbuild, `pnpm agent-image:bundle`)을 먼저 만들고 저장소 루트를 컨텍스트로 도커 빌드를 하며, 리눅스용 네이티브 판정 모듈은 Dockerfile의 Rust 단계가 만듭니다(처음 빌드는 오래 걸립니다). 이 저장소의 시험·CI는 이미지를 만들지 않으며, 만들어 돌려 본 적이 없습니다. codex는 이미지의 `/opt/b-studio/codex`에 root 소유로 있어 에이전트가 바꿀 수 없습니다(루트 파일 시스템은 읽기 전용, `--user node`). 훅은 감싸개가 아니라 codex가 늘 읽는 `/etc/codex/requirements.toml`(읽기 전용 마운트)에 있어, 에이전트가 이미지의 codex를 직접 불러도 적용됩니다(소스로 확인했고 실제 실행은 하지 않았습니다).
- **홈 볼륨은 자동으로 지우지 않습니다.** 로그인이 들어 있어 세션을 멈출 때 지우면 매번 다시 로그인해야 합니다. 필요하면 운영자가 `docker volume ls --filter name=b-studio-agent-uhome-`로 보고, 지울 것의 이름을 하나씩 `docker volume rm <이름>`으로 지웁니다(이름 패턴으로 한꺼번에 지우지 마세요: 다른 사람의 로그인이 함께 지워집니다).
- 컨테이너의 나가는 통신은 막지 않습니다(CLI가 모델에 닿아야 합니다). 믿지 않는 사용자에게 열지 마세요.

### API 모드용 모델 프록시 (서버 방식·컨테이너 방식, 운영자 설정, 실험)

컨테이너 안에서 API 모드(jangseung 자체 CLI) 세션을 열려면, 서버가 **모델 키를 대신 붙이는 프록시**를 켭니다. 컨테이너에는 키가 없습니다(환경 변수·관문 폴더·실행 인자·이미지 어디에도). 컨테이너의 자체 CLI는 스튜디오가 따로 띄우는 **전용 귀**(`127.0.0.1`의 임의 포트, 훅·MCP 관문과 같은 방식으로 컨테이너가 `host.docker.internal`로 부릅니다)의 `POST /api/model-proxy/v1/messages`로 요청하고, 서버가 설정의 키를 붙여 설정한 상류로 보냅니다. 인증을 끈 개인 PC의 컨테이너 방식(실험)에도 같은 설정이 필요합니다. 이 컴퓨터 방식은 이 설정과 상관없이 옛 동작 그대로입니다(서버 환경의 키를 모델 파일에 씁니다).

```bash
JANGSEUNG_MODEL_PROXY=1 \
JANGSEUNG_MODEL_PROXY_UPSTREAM=https://api.anthropic.com \
JANGSEUNG_MODEL_PROXY_API_KEY=… \
JANGSEUNG_MODEL_PROXY_MODELS=claude-opus-5,claude-sonnet-5 \
pnpm studio launch
```

| 변수 | 값 | 뜻 |
|---|---|---|
| `JANGSEUNG_MODEL_PROXY` | 정확히 `1` | 프록시를 켭니다. 꺼져 있으면 api 세션은 컨테이너에서 거절됩니다. 본 서버에는 이 경로도 앞단 예외도 없습니다 |
| `JANGSEUNG_MODEL_PROXY_UPSTREAM` | 상류의 기준 주소 | 서버가 `/v1/messages`를 붙여 부릅니다. 원격은 `https`여야 하고(키가 평문으로 나가지 않게), `http`는 루프백(`127.0.0.1`·`localhost`)만 됩니다. 계정 정보·질의·조각은 넣을 수 없습니다 |
| `JANGSEUNG_MODEL_PROXY_API_KEY` | 상류에 붙일 키 | 서버 프로세스만 읽습니다. 응답·오류·로그에는 가려서 내보냅니다 |
| `JANGSEUNG_MODEL_PROXY_MODELS` | 쉼표로 나눈 모델 이름 | 허용 목록입니다. 요청의 `model`이 여기 없으면 403이고 상류로 가지 않습니다. 세션이 고른 모델(없으면 라우팅)이 anthropic이고 이 목록에 있어야 터미널이 열립니다 |

- **스튜디오 본 서버의 주소·포트는 컨테이너에 주지 않습니다.** 전용 귀는 프록시 경로 하나만 알고(그 밖의 경로는 Host를 꾸며도 404), 받는 Host는 루프백 이름과 `host.docker.internal`뿐입니다. 컨테이너가 닿을 주소를 따로 적는 설정은 없습니다(옛 `JANGSEUNG_MODEL_PROXY_CONTAINER_URL`은 지웠고, 적어 두어도 쓰지 않습니다). 포트는 스튜디오를 띄울 때마다 달라지며 터미널을 열 때 관문 폴더 파일에 쓰입니다. 스튜디오가 컨테이너 안에서 돌아 호스트 루프백에 닿지 못하는 배포는 아직 지원하지 않습니다(재지 않았습니다).
- 위 값이 하나라도 빠지거나 틀리면 프록시는 닫히고 컨테이너의 api 세션도 거절됩니다(까닭에 빠진 변수를 적습니다).
- **세션 토큰**: 컨테이너가 가진 것은 이 세션에서만 통하는 토큰뿐이고, 세션별 관문 폴더(읽기 전용 마운트)의 파일에만 있습니다. 세션을 멈추거나 터미널을 닫으면 무효이고, 12시간이 지나도 무효입니다. 서버를 다시 띄워도 무효입니다(터미널을 다시 열면 새 토큰이 쓰입니다. 떠 있던 CLI는 401을 받으니 다시 띄우세요). 다른 세션의 토큰은 거절합니다.
- **상류는 서버 설정으로만 정합니다.** 요청의 본문·머리·질의로 상류·호스트·경로를 고를 수 없고, 질의는 `?beta=true`만 받으며, 상류가 다른 곳으로 리다이렉트해도 따라가지 않습니다. 상류가 이 서버의 키를 거절하면(401·403) 클라이언트에는 502로 바꿔 알립니다.
- **상한**: 요청 본문 8MiB(본문을 읽기 전에 자릅니다), 상류 응답 64MiB, 한 요청 10분, 세션당 동시 요청 4건(넘으면 429).
- **사용량**: 프록시는 상류 응답에서 읽은 토큰을 세션별·사람별로 셉니다(메모리, 서버를 다시 띄우면 처음부터). 사람별 토큰 한도 파일(`JANGSEUNG_USER_TOKEN_LIMIT`)에는 쓰지 않습니다 — 자체 CLI의 텔레메트리가 이미 그 파일에 더하므로 두 번 세지 않으려는 것이고, 그 때문에 한도는 CLI가 알리는 값에 기댑니다.
- **이 저장소의 시험은 가짜 상류(임시 포트)만 씁니다.** 실제 모델·실제 컨테이너·이미지 빌드는 하지 않았습니다.

### 휴대폰 연결 (짝짓기, 기본 꺼짐)

휴대폰 앱이 같은 와이파이에서 이 컴퓨터의 세션 터미널을 비추고 키를 보내게 합니다(ADR-249, 프로토콜은 [phone-protocol.md](phone-protocol.md)). **기본은 꺼짐이고, 꺼져 있으면 이 컴퓨터 밖의 어떤 주소도 열지 않습니다.**

- **켜기**: desk 설정 화면(`Ctrl-b g`)의 `휴대폰` 탭에서 맨 윗줄을 Enter로 켭니다. 켜면 이 컴퓨터의 **사설 네트워크 주소**(10.x, 172.16~31.x, 192.168.x, Tailscale의 100.64~127.x, 링크 로컬)마다 귀를 열고, 열린 주소와 포트(기본 38917)를 화면에 보입니다. 끄면 귀를 닫고 열린 연결을 모두 버립니다. 설정은 `~/.config/jangseung/phone/settings.json`(`$XDG_CONFIG_HOME`를 따릅니다)에 있고, 읽지 못하면 꺼짐입니다.
- **짝 맺기**: 같은 탭에서 `n`을 누르면 QR이 뜹니다. 휴대폰 앱의 "짝 맺기"로 비춥니다. 코드는 2분 안에 한 번만 쓸 수 있습니다. 기기는 10대까지이고 `x`로 끊습니다(끊으면 열린 연결도 그 자리에서 닫힙니다).
- **같은 와이파이**에서만 닿습니다. 사설 주소가 아닌 곳에서 온 연결은 끊습니다. **밖(LTE)에서 쓰려면 Tailscale 같은 사설망을 사람이 설치해 쓰세요**(계정과 설치는 사람이 합니다. jangseung은 그 주소를 사설 주소로 보고 받습니다). 공인 IP에 직접 여는 것은 지원하지 않습니다.
- **인증을 켠 서버**에서는 운영자가 서버 방식 터미널(`JANGSEUNG_SERVER_TERMINAL=1` 등, 아래 "인증을 켠 서버 방식에서 열기")을 열어 둔 때만 휴대폰으로 터미널 입력·화면 받기가 됩니다. 닫혀 있으면 세션 목록·상태·지금 변경만 되고 터미널은 `terminal_closed`로 거절합니다(요청마다 다시 봅니다).
- 휴대폰 관리 화면(켜기·QR·기기 끊기)은 개인 PC에서는 이 컴퓨터의 주소로 연 desk에서만 됩니다. 인증을 켠 서버에서는 주소를 보지 않고 로그인한 사용자 범위로만 다룹니다: 자기 짝 코드와 자기 기기, 스위치는 관리자만.
- 이 통로로 오는 요청은 짝을 맺을 때 desk를 쓰던 사람의 권한으로만 돌고, 터미널을 움직이는 일은 세션을 만든 사람만 됩니다(관리자 권한이 아닙니다). 부를 수 있는 API는 세션 목록·상태·지금 변경·터미널·에이전트 목록으로 한정됩니다.

| 변수 | 값 | 뜻 |
|---|---|---|
| `JANGSEUNG_PHONE` | 정확히 `1` | **인증을 켠 서버(token·proxy)에서** 짝짓기를 허용합니다. 없으면 desk에서 켤 수 없습니다. 켜는 것은 관리자만 합니다. 인증을 끈 개인 PC는 이 값을 보지 않습니다 |
| `JANGSEUNG_PHONE_HOSTS` | 쉼표로 나눈 주소 | 귀를 열 주소를 직접 정합니다(예: `192.168.0.5`). 정하면 자동으로 찾지 않고, 상대 주소가 사설인지 보는 확인을 끕니다(정한 주소의 책임은 운영자에게 있습니다) |
| `JANGSEUNG_PHONE_DIR` | 폴더 | 서버 키·기기 목록·설정을 두는 폴더(시험용). 기본 `~/.config/jangseung/phone`(폴더 0700, 파일 0600) |

- 서버 키(`server-key.json`)를 지우면 짝 맺은 기기가 모두 끊깁니다(다시 짝 맺습니다). 파일 권한이 넓거나 링크면 쓰지 않고 까닭을 알립니다.
- 이 통로는 실제 LAN·폰으로 확인하지 않았습니다(시험은 127.0.0.1의 임시 포트).

### 이 컴퓨터의 CLI로 열기 (기본)

기본 방식입니다. 컨테이너 안에서 열려면 `JANGSEUNG_TERMINAL=container`를 줍니다(`JANGSEUNG_EXPERIMENTAL=1 JANGSEUNG_TERMINAL=container pnpm studio launch`).

```bash
JANGSEUNG_EXPERIMENTAL=1 pnpm studio launch
```

- 터미널은 **평소 쓰는 로그인 셸**(zsh, bash)로 열리고, 세션의 작업 복사본에서 `claude`가 한 번 뜹니다. 로그인·설정·플러그인은 이 컴퓨터의 것 그대로입니다. 에이전트 컨테이너는 뜨지 않습니다.
- 훅과 jangseung 도구는 `claude`를 부를 때 실행 인자로 붙습니다. 그 터미널 안에서는 `claude`가 인자를 붙여 주는 셸 함수라서, CLI에서 나왔다가 다시 띄워도 검증이 붙습니다. `~/.claude`는 건드리지 않습니다.
- zsh·bash가 아닌 셸에서는 처음 띄울 때만 확실히 붙습니다. 다시 띄울 때는 터미널에 찍히는 경로로 띄우세요.
- 터미널의 환경에는 정해 둔 이름(`HOME`, `SHELL`, 로캘, `SSH_AUTH_SOCK` 등)만 넘기고, 나머지는 셸의 시작 파일이 평소처럼 만듭니다. 스튜디오를 띄운 환경에만 있는 값을 넘기려면 `JANGSEUNG_TERMINAL_ENV`에 이름을 쉼표로 적습니다(예: `HTTPS_PROXY,AWS_PROFILE`).
- `claude`가 PATH에 없으면 `JANGSEUNG_CLAUDE_BIN`에 절대 경로를 적습니다(없으면 터미널을 열지 않고, 컨테이너 방식으로 띄우는 길을 함께 알립니다).
- 세션의 AI가 Codex(`codex` 백엔드)면 `claude` 대신 `codex`를 띄웁니다(ADR-180). 훅·jangseung 도구·사용량 텔레메트리는 `codex`를 부를 때 설정 덮어쓰기(`-c`)로 붙고, 토큰은 실행 인자가 아니라 관문 폴더의 환경 파일로 넘깁니다. 처음 열면 Codex가 "Hooks need review"를 묻습니다. **Trust all and continue**를 고르면 그 뒤 세션에서는 다시 묻지 않습니다(jangseung이 대신 믿지 않습니다). `codex`가 PATH에 없으면 `JANGSEUNG_CODEX_BIN`에 절대 경로를 적습니다. 실험 백엔드도 같습니다(`JANGSEUNG_COMMANDCODE_BIN`, `JANGSEUNG_OPENCODE_BIN`, `JANGSEUNG_GEMINI_BIN`). 컨테이너 방식은 claude만 씁니다.
- jangseung이 띄운 `codex`는 시작할 때 스스로 업데이트를 확인하지 않습니다(`check_for_update_on_startup=false`). 업데이트는 평소 터미널에서 직접 합니다. 화면의 "CLI 떠 있음"은 첫 요청 전이라도 `codex`가 뜨면 켜집니다.
- `studio desk`의 새 요청(`Ctrl-b n`)을 **터미널로** 보내면 첫 요청은 CLI 실행 인자(`claude "<요청>"`, `codex "<요청>"`)로 넘어갑니다. 키 입력으로 넣지 않습니다. CLI가 먼저 묻는 것이 있으면(폴더 신뢰를 미리 적지 못했을 때 등) 사람이 그 칸에서 답하고, 답한 뒤 요청이 이어집니다.
- **세션 폴더의 신뢰는 jangseung이 미리 적습니다**(ADR-222). 복사 모드 세션(Fleet·작업 분해 레인·일반 세션)을 만들 때, 그 작업 복사본의 실제 경로를 claude 설정 파일의 `projects["<경로>"].hasTrustDialogAccepted`에 적어 새 폴더마다 뜨는 신뢰 창을 없앱니다. 기본 계정은 `~/.claude.json`, 다른 계정은 그 설정 폴더의 `.claude.json`이고, 세션을 지우면 그 기록도 지웁니다. 원본 폴더를 claude에서 한 번 믿어 둔 경우에만 적고(세션 폴더의 내용이 원본에서 오기 때문), 세션 폴더의 `.claude/settings.json`·`.claude/settings.local.json`·`.mcp.json`이 원본과 다르거나 다른 세션에서 이어받은 세션(작업 분해 레인)이면 적지 않습니다. 세션 폴더 루트 안의 실제 폴더만 적고, 설정 파일이 없거나 JSON이 깨졌으면 아무것도 쓰지 않고 claude가 평소처럼 신뢰 창을 띄웁니다(이때 세션 알림에 까닭이 남습니다). 사용자가 연 로컬 폴더와 권한 확인 창은 대신 고르지 않습니다. 셸 시작 파일이 `CLAUDE_CONFIG_DIR`을 따로 내보내는 환경이면 jangseung이 그 파일을 알 수 없으니, 기본 계정의 설정 폴더를 `JANGSEUNG_CLAUDE_CONFIG_DIR`에 적으세요(그 폴더의 `.claude.json`을 씁니다).
- **격리가 없습니다.** CLI는 이 컴퓨터의 다른 파일에도 닿습니다. 평소 터미널에서 CLI를 쓰는 것과 같은 신뢰 수준입니다. 작업 복사본의 `.git`도 읽기 전용이 아닙니다(CLI에는 커밋하지 말라고 알립니다. 체크포인트는 jangseung이 남깁니다).
- 관문 설정 파일은 같은 사용자의 것이라 에이전트가 고칠 수 있습니다. 그래서 터미널이 열려 있는 동안 그 파일이 쓴 그대로인지 계속 보고(다르면 되돌리고 알립니다), 훅 없이 뜬 CLI도 찾아 알립니다(이슈 #695). 작정한 우회는 막지 못합니다 — 그 경우의 답은 컨테이너 방식입니다.

### 여러 AI 계정

Claude Code와 Codex는 CLI마다 계정을 여럿 둘 수 있습니다. 계정은 이름, CLI, 설정 폴더입니다. 설정 폴더는 CLI가 로그인 정보와 대화 기록을 두는 자리로, claude에는 `CLAUDE_CONFIG_DIR`, codex에는 `CODEX_HOME`로 넘깁니다. 개인 PC 모드에서만 씁니다.

- 계정 목록은 `~/.config/jangseung/accounts.json`(`XDG_CONFIG_HOME`이 있으면 그 아래)에 이 사용자만 읽게(0600) 둡니다. 꼴은 `{ "accounts": [{ "id", "name", "backend", "configDir", "sprite"? }] }`입니다. 손으로 고치다 깨지면 jangseung은 그 파일을 덮어쓰지 않고 까닭을 알립니다.
- 계정을 더하고, 로그인하고, 이름·그림을 바꾸고, 빼는 일은 `studio desk`의 설정 화면(`Ctrl-b g`)에서 합니다([터미널 작업대](getting-started.md#터미널-작업대studio-desk)).
- `sprite`는 그림 폴더(`~/.config/jangseung/sprites/`) 기준 상대 경로의 PNG·GIF입니다(예: `marco.png`, `pokemon/25.gif`). 하위 폴더는 셋까지이고, 점으로 시작하는 이름(`..`, 숨은 폴더), 빈 이름, 역슬래시, 제어 글자는 받지 않습니다. desk는 그림 폴더에서 찾은 파일 목록(링크와 숨은 파일은 빠집니다)에 있는 파일만 읽습니다. 이 그림은 `studio desk` 사용량 화면의 계정 그림이 되고, `GET /api/agents`의 세션 항목에 실린 `accountId`로 그 계정 세션의 카드 그림도 됩니다.
- 설정 폴더가 없는 계정은 **기본 계정**입니다. 지금처럼 `~/.claude`·`~/.codex`(또는 셸에서 정한 값)를 씁니다. 기본 계정은 파일에 없어도 목록에 늘 있고, 이름과 그림만 붙일 수 있습니다.
- 더하는 계정의 설정 폴더는 홈 아래의 다른 폴더여야 합니다(`~/.claude-work` 등). 기본 계정 폴더나 다른 계정이 쓰는 폴더는 받지 않습니다. jangseung은 그 폴더를 만들지도, 지우지도, 안의 파일을 읽지도 않습니다. 계정을 지우면 목록에서만 빠지고 폴더는 남습니다.
- 로그인은 계정마다 따로 합니다. `POST /api/ai-accounts/{id}/login`이 그 계정의 설정 폴더로 CLI의 로그인 명령을 띄우고, 상태는 `GET /api/ai-accounts/{id}/status`로 봅니다. 터미널에서 직접 할 때는 `CLAUDE_CONFIG_DIR=~/.claude-work claude`처럼 띄운 뒤 `/login`합니다.
- 세션을 만들 때 `accountId`를 주면(`POST /api/sessions`의 직접 고름이나 백엔드 고름) 그 계정을 세션 기록에 남기고, 세션 터미널·대화 러너·로그인 확인이 모두 그 설정 폴더로 CLI를 띄웁니다. 터미널에서는 `claude`·`codex` 감싸개가 변수를 정하므로, 셸 시작 파일이 같은 변수를 정해도 세션의 계정이 이깁니다. 스튜디오를 다시 띄우거나 멈췄다가 이어서 작업해도 같은 계정입니다.
- 라우팅 규칙의 대상과 기본값에 `accountId`를 적으면 규칙이 계정까지 고릅니다. 로그인돼 있지 않은 계정은 건너뛰고 다음 후보로 갑니다. 계정을 적지 않은 옛 규칙은 그대로 기본 계정입니다.
- 여러 AI 비교(`POST /api/fleets`, `studio desk`의 `Ctrl-b f`)의 후보에도 `accountId`를 적습니다. CLI 후보에만 쓰고(api 후보에 적으면 400), 비교를 만들기 전에 그 계정의 설정 폴더로 로그인을 확인합니다. 같은 CLI·같은 계정은 한 번만 확인합니다.
- 세션의 계정이 목록에서 빠지면 그 세션의 터미널과 요청은 다른 계정으로 대신 띄우지 않고 까닭을 알립니다. 새 세션을 만드세요.
- `studio desk`의 새 요청(`Ctrl-b n`)에서 한 CLI에 계정이 둘 이상이면 Tab 선택지가 계정마다 나뉩니다(예: "Codex · 피오").
- Codex의 훅 신뢰("Hooks need review")는 설정 폴더마다 따로 기억합니다. 새 계정으로 처음 열면 한 번 묻습니다.
- 컨테이너 방식 터미널은 기본 계정만 씁니다.
- 사용량(`GET /api/usage/limits`)은 이 목록의 Claude Code·Codex·Gemini 계정 전부(기본 계정 포함)를 읽고, 계정 이름과 그림을 함께 돌려줍니다. 같은 설정 폴더를 가리키는 계정은 한 번만 읽습니다. 목록 파일이 깨졌으면 기본 계정들만 읽고 그 까닭을 `warning`으로 알립니다.
- **실측하지 않은 것**: macOS에서 Claude Code는 로그인 정보를 키체인에 둡니다. `CLAUDE_CONFIG_DIR`마다 키체인 항목이 따로 생기는지는 버전에 따라 다르다는 보고가 있고 이 컴퓨터에서 재 보지 않았습니다. 두 계정이 같은 로그인을 보이면 `security dump-keychain | grep "Claude Code"`로 항목을 확인하세요.

## 그 밖의 서버 환경 변수

실행 모드, 인증, 토큰 한도처럼 자주 쓰는 환경 변수는 [운영 문서](operations.md)에 있습니다. 아래는 거기에 없던 것입니다. 모두 스튜디오를 띄울 때 읽습니다.

**이름 바꾸기(2026-12): 환경 변수 이름이 `B_STUDIO_*`에서 `JANGSEUNG_*`로 바뀌었습니다.** 옛 이름 `B_STUDIO_*`도 한동안 읽습니다. 새 이름이 있으면 새 이름이 이기고(값이 빈 문자열이어도), 없을 때만 옛 이름을 읽습니다. 다만 인증 방식은 `JANGSEUNG_AUTH`와 `B_STUDIO_AUTH`가 서로 다른 방식을 가리키면(빈 값은 `none`) 시작을 거절합니다. 빈 새 값이 옛 `token` 설정을 가려 인증이 꺼지지 않게 하려는 것입니다. 터미널에 더 넘기는 이름(`JANGSEUNG_TERMINAL_ENV`)과 셸 칸에는 두 접두사 모두 넘어가지 않습니다. 이 문서의 이름은 모두 새 이름입니다.

**이름 바꾸기(2026-12): 사용자 기기의 데이터 폴더가 `~/.cache/b-studio`·`~/.config/b-studio`·`~/.b-studio`에서 `~/.cache/jangseung`·`~/.config/jangseung`·`~/.jangseung`로 바뀌었습니다.** 옛 자리도 계속 씁니다. 자리마다(`launch`·`auth`·`sessions`·`update-check.json`·`desk.json`·`sprites`처럼 하위 폴더나 파일 하나마다) 새 자리가 있으면 새 자리, 없고 옛 자리가 있으면 옛 자리, 둘 다 없으면 새 자리를 씁니다. 폴더 하나로 고르지 않으므로 새 자리에 다른 파일이 생겨도 옛 자리의 기록은 그대로 읽습니다. 링크도 있는 것으로 보고, 옮기거나 복사하거나 지우지 않습니다. 환경 변수로 자리를 직접 준 값(`JANGSEUNG_AUTH_STATE_DIR` 등)은 그대로 쓰고, 로그아웃·무효화 기록(`auth`)만 환경 변수가 없을 때 새 자리와 옛 자리를 모두 읽어 합칩니다(한쪽이라도 읽지 못하면 인증을 건너뛰지 않고 닫습니다). `JANGSEUNG_AUTH_STATE_DIR`로 폴더를 준 배포는 그 폴더 하나만 읽으므로, 옛 기본 자리(`~/.cache/b-studio/auth/revocations.json`)에 남은 무효화가 있으면 그 폴더로 직접 옮기세요. `jangseung exec`는 desk 소켓 폴더(`desk-exec`)를 새 자리와 옛 자리 모두에서 찾습니다.

| 변수 | 하는 일 | 기본값 |
|---|---|---|
| `JANGSEUNG_ANTHROPIC_MODEL` | API 모드에서 모델 레지스트리(`JANGSEUNG_MODEL_REGISTRY`)를 정하지 않았을 때 쓰는 Claude 모델 이름 | `claude-opus-5` |
| `JANGSEUNG_ANTHROPIC_CONTEXT` | 위 기본 모델의 컨텍스트 크기(토큰). 0 이하이거나 숫자가 아니면 기본값을 씁니다 | `200000` |
| `JANGSEUNG_OPENCODE_MODEL` | `opencode` 백엔드의 모델(`provider/model`). 세션에서 고른 모델이 먼저입니다. 둘 다 없으면 실행이 "모델을 골라야 합니다" 오류로 끝납니다 | 없음 |
| `JANGSEUNG_GEMINI_MODEL` | Gemini CLI 백엔드의 모델(예: `gemini-2.5-pro`). 세션에서 고른 모델이 먼저이고, 둘 다 없으면 같은 오류로 끝납니다 | 없음 |
| `JANGSEUNG_SKIP_NATIVE_BUILD` | `1`이면 `pnpm install`의 `postinstall`(`scripts/build-native.mjs`)이 Rust 모듈 빌드를 건너뜁니다. cargo가 없는 운영 이미지의 node 단계가 앞 단계에서 빌드한 `jangseung_node.node`를 복사해 쓸 때 씁니다(`apps/studio/Dockerfile`). 이 파일이 없으면 판정을 하지 못해 던지므로 개발 환경에서는 쓰지 않습니다 | 없음 |
| `JANGSEUNG_CONTAINER_RUNTIME` | 더는 지원하지 않습니다. 값이 있으면 조용히 기본 런타임으로 떨어지지 않고 시작을 거절합니다(ADR-221). 서비스 컨테이너는 Docker 기본 런타임으로 돕니다 | 없음 |
| `JANGSEUNG_AUTH_STATE_DIR` | 로그아웃한 세션과 운영자가 무효화한 사용자를 적는 파일(`revocations.json`)의 폴더 | `~/.cache/jangseung/auth` |
| `JANGSEUNG_GIT_AUTHOR_NAME` · `JANGSEUNG_GIT_AUTHOR_EMAIL` | 체크포인트 커밋의 작성자. 둘 다 있어야 씁니다. 저장소나 전역 git 훅이 커밋 작성자를 검사할 때 정합니다. 스튜디오를 띄우는 셸에 적고, 바꾸면 스튜디오를 다시 켭니다 | 없음(`checkpoints@b-studio.local`) |
| `JANGSEUNG_PROJECT_REGISTRY` | 등록한 프로젝트 목록 파일 | `~/.config/jangseung/projects.json` |
| `JANGSEUNG_TASK_PLANS_DIR` | 작업 분해 계획을 저장하는 폴더 | `~/.cache/jangseung/task-plans` |
| `JANGSEUNG_MODEL_OBSERVATIONS_FILE` | API 모드의 모델 라우터가 쓰는 모델별 실측 기록(게이트 통과 여부 등, 최근 5,000건) | `~/.cache/jangseung/model-observations.json` |
| `JANGSEUNG_MODEL_DEFAULTS_FILE` | 프로젝트·백엔드마다 마지막에 고른 모델을 기억하는 파일. 새 세션의 기본 모델이 됩니다 | `~/.cache/jangseung/model-defaults.json` |
| `JANGSEUNG_CLAUDE_USAGE_API` | `0`이면 쉬는 Claude 계정의 한도를 사용량 API로 묻지 않습니다. 이 API는 Claude Code의 `/usage`가 부르는 것으로 문서가 없고, 구독 토큰을 Claude Code 밖에서 쓰는 것이라 약관상 회색지대입니다. 계정마다 10분에 한 번만 묻고 429면 물러납니다(ADR-187) | 켬 |
| `JANGSEUNG_BACKEND_RULES_FILE` | desk의 새 요청이 AI를 고를 때 쓰는 규칙 파일. desk 설정 화면(`Ctrl-b g`)의 라우팅 규칙 탭이 씁니다(ADR-179) | `~/.cache/jangseung/backend-rules.json` |

벤치·부하 시험이 자식 프로세스에 넘기는 값(`JANGSEUNG_BENCH_*`)과 터미널·관문이 컨테이너나 훅에 넘기는 값(`JANGSEUNG_TTY_*`, `JANGSEUNG_TERMINAL_COMMAND`, `JANGSEUNG_GATE_TOKEN`, `B_STUDIO_LOAD`)은 jangseung이 스스로 채우므로 설정하지 않습니다.

## 팀 워크플로

모델 하네스가 Pi·Claude·API 중 무엇이든 같은 실행 기준을 적용합니다. 프롬프트 파일은 에이전트를 안내하지만, 아래 정책은 Tool Gateway가 다시 검사합니다.

```yaml
workflow:
  required: [plan, implement, run, browser_check, contract_check, test, review, checkpoint]
  tests:
    - { name: web-lint, service: web, command: [pnpm, lint] }
    - { name: api-unit, service: api, command: [./gradlew, test], maxAttempts: 2 }
  pageChecks:
    - { service: web, path: /orders, expectStatus: 200, expectText: 주문 목록 }
    - service: web
      path: /orders
      expectFromApi: { service: api, path: /api/orders, jsonPath: "$[0].customerName" }
    - { service: web, path: /dashboard, expectStatus: 200, expectAnyText: ["45000", "45,000"] }
    - { service: web, path: /, mode: browser, expectText: 주문, viewport: { width: 390, height: 844 }, noHorizontalScroll: true }
    - { service: web, path: /live/1, mode: browser, expectInViewport: ["바로 주문", "주문하려면 로그인하세요"] }  # 스크롤 없이 첫 화면에 보여야 하는 글자
    - service: web
      path: /orders
      mode: browser
      steps:
        - { click: "[data-testid=refresh]" }
        - { fill: { selector: "#q", text: 김토스 } }
        - { press: Enter }
        - { waitFor: "text=김토스" }
      expectText: 김토스
    - service: web
      path: /orders
      mode: browser
      viewport: mobile
      maxLoadMs: 2500
  concurrencyChecks:
    - name: stock-race
      service: api
      method: POST
      path: /api/products/1/orders
      body: '{"qty":1}'
      headers: { content-type: application/json }
      concurrent: 10
      expect:
        successCount: { exactly: 1 }
        then: { method: GET, path: /api/products/1, jsonPath: "$.stock", equals: 0 }
  loadChecks:
    - name: orders-p95
      service: api
      method: GET
      path: /api/orders
      concurrent: 100
      requests: 1000
      expect: { p95Ms: 200 }
  allowedTools: [list_files, read_file, write_file, edit_file, delete_file, run_in_service, restart_service, service_logs, service_stats, http_request, get_contract]
  deniedCommands: [npm publish, git push, terraform apply]
  requireApprovalFor: [restart_service]
  protectedPaths: [.env, .github/workflows, infra, migrations]
  evaluationAssets: [tests/acceptance]
  maxChangedFiles: 20
```

| 키 | 적용 방식 |
|---|---|
| `required` | 순서대로 확인할 단계. 이 중 `run`·`browser_check`·`contract_check`·`test`·`concurrency_check`·`load_check`·`review`는 게이트가 직접 실행해 판정하며, 통과 기록이 없으면 완료로 인정하지 않습니다. 생략하면 `plan → implement → run → contract_check → review → checkpoint`에 선언한 `pageChecks`·`tests`·`concurrencyChecks`·`loadChecks` 단계를 더합니다 |
| `tests` | `test` 단계에서 서비스 컨테이너 안에서 실행할 명령. 종료 코드 0이어야 통과하고, 실패 시 출력 끝 30줄(시크릿 가림)을 모델에게 돌려줍니다. 한 명령당 10분 제한 |
| `pageChecks` | `browser_check` 단계에서 재시작한 서비스의 화면을 확인합니다. `mode: http`(기본)는 응답 상태 코드와 본문 문구만 봅니다. `mode: browser`는 헤드리스 Chromium으로 렌더링하고 클라이언트 스크립트를 실행한 뒤 렌더링된 문구, 잡히지 않은 스크립트 예외, `console.error`, 실패한 요청(4xx·5xx·연결 실패, 브라우저가 스스로 여는 `/favicon.ico` 제외)을 실패로 봅니다. `viewport`로 창 크기를 정하고 `noHorizontalScroll: true`면 가로 넘침도 실패로 봅니다. `allowConsoleErrors: true`는 콘솔 오류와 실패한 요청을 허용합니다. `steps`는 `mode: browser`에서만 쓸 수 있고, 페이지를 연 뒤 순서대로 실행할 상호작용을 최대 10개까지 적습니다. 각 단계는 `click`(선택자 클릭)·`fill`(`{ selector, text }` 입력)·`press`(키 입력, 예: `Enter`)·`waitFor`(선택자 대기) 중 정확히 하나를 가지며, 임의 스크립트는 실행하지 않습니다. 단계가 실패하면 그 자리에서 멈추고 몇 번째 단계였는지 알립니다. `expectText`는 단계를 모두 마친 뒤의 화면을 봅니다. `expectAnyText`는 그중 **하나라도 있으면 통과**하는 문구 목록(1~5개)입니다(같은 값의 표기가 갈릴 때, 예: `45000`/`45,000`). `expectAllText`는 **모두 있어야 통과**하는 문구 목록(1~5개)이고, 실패하면 빠진 문구만 알립니다(한 화면에 여러 값이 함께 보여야 할 때, 예: 샘플 주문 세 건의 고객 이름). `expectInViewport`는 `mode: browser` 전용으로, 적은 글자(1~5개)가 **스크롤하지 않은 첫 화면에 온전히 보여야 통과**합니다(`expectText`는 DOM에 있기만 하면 통과해서, 안쪽 스크롤 영역에 잘린 버튼을 잡지 못합니다). `steps`를 마친 뒤 `viewport`(없으면 기본 창) 크기로 잽니다. 글자를 담은 가장 안쪽 요소가 렌더링돼 있고(크기가 0이 아니고 `display:none`·`visibility:hidden`이 아님), 그 사각형이 창 안에 들어 있고, `overflow`가 `visible`이 아닌 조상(안쪽 스크롤 영역)에 잘리지 않아야 보인다고 봅니다. 오차는 1px까지 허용하며, 같은 글자를 담은 요소가 여럿이면 하나라도 보이면 통과합니다. 투명하거나(`opacity`) 2px보다 작은 상자에 든 글자, 다른 요소에 덮인 글자는 보이는 것으로 치지 않고, `steps`가 창을 스크롤해 둔 상태면 첫 화면이 아니므로 실패합니다. 실패하면 어느 글자가 창 아래로 몇 px 넘쳤는지, 어떤 조상에 잘렸는지, 화면에 없는지, 숨겨졌는지와 창 크기를 알립니다. 헤드리스 브라우저를 못 띄우면 이 확인은 건너뛰지 않고, `fallbackProbe`가 없으면 화면 확인 전체가 실패하고, 있으면 "확인하지 못했다"는 참고 문구가 결과에 남습니다. 자동 화면 확인(`autoPageChecks`)에는 없습니다. `maxLoadMs`를 적으면 워밍업 뒤 첫 이동의 `load`까지 걸린 시간이 예산(ms)을 넘을 때 실패합니다(재지 못해도 통과로 보지 않습니다). 로드 시간은 예산을 적은 확인만 재어 결과에 남깁니다(재려면 페이지를 한 번 더 열어야 하기 때문입니다). 브라우저 전용 옵션을 `http`에 쓰면 불러올 때 거부합니다. `expectFromApi`를 적으면 api를 먼저 불러 그 값이 화면 글자에 있는지 확인합니다(아래 'api 값 확인') 통과한 확인은 무엇을 쟀는지(상태 코드, 화면에 있던 문구, 첫 화면에 보인 글자와 창 크기, 오류 건수, 허용했거나 보지 않은 것)를 결과에 남깁니다. |
| `concurrencyChecks` | `concurrency_check` 단계에서 같은 요청을 `concurrent`(2~20)개 동시에 보내 결과 불변식을 확인합니다. k6 같은 부하 도구 없이 서버에서 `Promise.all`로 보내고, 요청마다 타임아웃을 겁니다. **세션 서비스의 출처로만** 요청합니다. `expect`에는 `successCount`(`exactly`/`atMost`), `allStatusIn`(허용 상태 코드), `then`(동시 요청 뒤 `GET`으로 JSON 값을 확인: `jsonPath`는 `$.stock` 같은 단순 경로, `equals`는 숫자나 문자열) 중 최소 하나를 적습니다. 통과해도 성공 건수·상태 분포·`then` 값을 결과에 남기고, 실패하면 원인을 추정하지 않고 숫자만 돌려줍니다 |
| `loadChecks` | `load_check` 단계에서 같은 요청을 동시에 많이 보내 **응답 시간**을 잽니다(최대 5개). 호스트가 아니라 샌드박스 네트워크 안의 일회용 컨테이너에서 보냅니다. 아래 [부하 확인](#부하-확인-loadchecks)에 따로 적었습니다 |
| `autoPageChecks` | **이번 실행에서 바뀐 Next.js 페이지(와 바뀐 컴포넌트·유틸을 쓰는 페이지)를 게이트가 스스로 찾아 열어 봅니다**(선택, 기본 없음). `service`는 `source: managed`이면서 템플릿이 `nextjs`여야 합니다. 아래 '바뀐 페이지 자동 확인' |
| `allowedTools` · `deniedCommands` · `requireApprovalFor` | 도구 호출이 샌드박스에 닿기 전에 실행기가 막습니다. `allowedTools`를 적으면 **목록에 없는 도구는 모델에게 보이지도 않습니다.** 플랫폼이 상황에 따라 더하는 도구(조율 게시판 `post_note`·`read_notes`)도 쓰려면 목록에 넣어야 합니다. 되묻기 `ask_user`·방식 제안 `propose_mode`·어긋남 알림 `report_mismatch`는 없어졌고(터미널의 CLI가 사용자에게 직접 묻습니다), 옛 `studio.yaml`에 이 이름이 있어도 오류는 아니며 무시됩니다 |
| `protectedPaths` | 쓰기 도구 호출을 막고, `review` 단계에서 전체 변경 파일을 한 번 더 확인합니다. `.env`처럼 점으로 시작하는 경로는 `.env.local` 같은 변형도 막습니다 |
| `evaluationAssets` | **에이전트가 고치면 안 되는 평가 자산**(인수 테스트, 기대값 파일, 판정 스크립트)의 경로. 게이트가 실행 시작 때 그 파일들의 지문을 떠 두고 검사 때 디스크를 직접 견줘, 하나라도 더해지거나·바뀌거나·지워졌으면 실패합니다(`tests`가 있으면 `test` 단계, 없으면 `review` 단계). 파일 도구뿐 아니라 셸 명령·`run_in_service`로 고친 것도 잡습니다. 파일 도구의 쓰기는 `protectedPaths`처럼 미리 막습니다. 에이전트가 같은 실행에서 이 선언을 지워도 그 실행에는 시작 때 선언이 쓰입니다. 링크·특수 파일이 있거나 파일이 2000개를 넘으면 실패합니다(선언을 좁히세요). 평가 자산은 사람이 고칩니다 — 스튜디오 밖에서 고친 것은 다음 요청부터 기준이 됩니다. 서비스 컨테이너와 터미널 에이전트 컨테이너에는 **마지막 체크포인트에 커밋된 판**이 읽기 전용으로 붙어, 컨테이너 안 명령은 테스트 중이든 아니든 쓸 수 없고 테스트는 그 판으로 돕니다. 작업 복사본에서 고친 평가 자산은 체크포인트로 남은 뒤부터 테스트에 쓰입니다. 선언을 바꾸면 샌드박스를 새로 만들 때부터 반영됩니다 |
| `maxChangedFiles` | `review` 단계에서 한 요청의 변경 파일 수 상한을 확인합니다 |
| `maxTurns` | 한 요청 안에서 모델이 쓸 수 있는 턴(모델 호출) 상한(1~300). 생략하면 상한을 두지 않습니다. 아래 '턴 상한' |

불러올 때 검사하는 규칙:

- `required`에 `test`가 있으면 `tests`가, `browser_check`가 있으면 `pageChecks`가, `concurrency_check`가 있으면 `concurrencyChecks`가, `load_check`가 있으면 `loadChecks`가 최소 하나 있어야 합니다. 실행할 수단이 없는 필수 단계는 통과처럼 보이기만 하기 때문입니다.
- `tests`·`pageChecks`·`concurrencyChecks`·`loadChecks`의 `service`는 `source: managed` 서비스여야 합니다. `pageChecks.expectFromApi.service`(값을 꺼낼 api)도 마찬가지입니다.
- `autoPageChecks.service`는 `source: managed`이면서 템플릿이 `nextjs`인 서비스여야 합니다(열어 볼 경로를 app 라우터 구조에서 찾습니다).
- 테스트·동시 요청 확인·부하 확인 이름은 서로 중복될 수 없습니다.
- `workflow.releaseRequires`는 더는 지원하지 않습니다. 운영 배포를 지운 뒤 아무 일도 하지 않던 항목이라, 적어 두면 조용히 무시하지 않고 "이 항목을 지우세요"로 거절합니다(빈 값·`~`·`[]`도 같습니다).
- `concurrencyChecks.headers`는 5개까지이고, JSON 본문(`body`)은 8KB 이하입니다. `Authorization`·`Cookie` 같은 인증 헤더는 비밀 값을 담으므로 거부합니다(studio.yaml은 저장소에 커밋됩니다). 인증이 필요하면 서비스가 `secrets`의 환경 변수를 읽게 하세요.

### 부하 확인 (`loadChecks`)

"동시 1,000건에서 p95 200ms 이내" 같은 응답 시간 요구를 게이트가 직접 잽니다(ADR-163).

```yaml
workflow:
  loadChecks:
    - name: reject-p95
      service: api
      method: POST
      path: /api/orders
      headers: { Idempotency-Key: "k-{{uuid}}" }
      body: '{"productId":1,"qty":1,"n":{{seq}}}'
      concurrent: 1000        # 동시에 열어 둘 연결 수 (1~1000)
      requests: 1000          # 재는 요청의 전체 건수 (concurrent~10000, 생략하면 concurrent)
      warmup: 0               # 재기 전에 보내는 준비 요청 수 (0~1000, 응답 시간에 넣지 않음)
      expect:
        p95Ms: 200            # p50Ms · p95Ms · p99Ms · maxMs 중 하나 이상
        latencyOf: [409]      # 이 상태 코드의 응답만으로 응답 시간을 냄 (생략하면 전부)
        successCount: { exactly: 50 }
        allStatusIn: [201, 409]
```

| 항목 | 내용 |
|---|---|
| 어디서 보내나 | 샌드박스의 internal 네트워크에 붙인 일회용 컨테이너. 서비스 이름과 컨테이너 포트(`http://api:8080`)로 직접 부릅니다. 호스트로 공개한 포트를 거치지 않습니다 |
| 러너 | 샌드박스 출입구(edge)와 같은 이미지(`node:22-bookworm-slim`)에서 도는 jangseung의 스크립트. 새 이미지를 받지 않습니다(`--pull never`). 마운트·공개 포트·환경 변수가 없고, 읽기 전용 파일 시스템에 권한을 모두 내려놓은 채 돕니다 |
| 응답 시간의 뜻 | 요청을 연결에 실어 보낸 때부터 응답 본문을 다 받을 때까지. 연결은 미리 맺어 두므로 들어가지 않고, 연결에 걸린 시간은 따로 남깁니다 |
| 요청의 모양 | 연결 `concurrent`개가 `requests`건을 나눠 보냅니다. 각 연결은 앞 요청의 응답을 받은 뒤 다음 요청을 보냅니다 |
| `{{seq}}`·`{{uuid}}` | `path`·`headers` 값·`body`에서 요청 번호(1부터)와 요청마다 새 값으로 바뀝니다. 멱등 키처럼 요청마다 달라야 하는 값에 씁니다 |
| 제한 시간 | 요청 하나 10초, 전체 60초. 넘긴 요청은 "응답을 받지 못한 요청"입니다 |
| 순서 | 화면 확인·테스트·동시 요청 확인이 모두 끝난 뒤, 선언한 순서대로 하나씩 잽니다(서로의 부하가 섞이지 않게). 한 번의 실패를 재시도로 덮지 않습니다 |

통과하면 실행 결과의 확인 기록에 무엇을 쟀는지 남습니다(요청, 기준과 잰 값, 상태 코드 분포, 러너의 밀림).

통과하지 않는 경우:

- 응답 시간이 기준을 넘음.
- **응답을 받지 못한 요청이 하나라도 있음**(연결 실패, 제한 시간 초과). 느린 요청이 표본에서 빠진 채 통과하지 않게 합니다.
- 응답 시간을 잴 응답이 없음(`latencyOf`의 상태 코드가 한 건도 없는 경우 등).
- **서버 오류(5xx)가 있음.** 빨리 실패하는 서비스가 응답 시간 기준을 통과하지 않게 합니다. 일부러 받는 것이면 `allStatusIn`에 적습니다.
- `successCount`·`allStatusIn`이 어긋남.

알아 둘 것:

- **로컬 기계 하나에서 잰 값입니다.** 러너와 서비스가 같은 도커 VM의 CPU를 나눠 씁니다. 운영 성능을 뜻하지 않습니다.
- 러너는 응답 시간을 **높게 잴 수는 있어도 낮게 재지는 않습니다**(응답을 받아 놓고 시각을 늦게 적을 수는 있어도 일찍 적지는 못합니다). 응답이 흩어져 오면 p95가 1~5ms, 1,000건이 같은 순간에 돌아오면 19~36ms 높게 나왔습니다(ADR-163의 실측). 기준을 넘겼을 때 러너가 많이 밀렸으면 실패 사유에 그 값을 함께 알립니다.
- 요청마다 다른 로그인이 필요한 시나리오(사용자 1,000명이 각자 주문)는 선언할 수 없습니다. `Authorization`·`Cookie` 헤더는 받지 않습니다.
- **서비스가 일부러 거절하는 요청도 셉니다.** 과부하 방지 장치가 503으로 돌려보내는 서비스는 `allStatusIn: [200, 503]`과 `latencyOf: [200]`으로 "200과 503만 나오고, 200으로 답한 응답의 p95"를 선언합니다. 실제 세션에서 동시 100건 중 73%가 503이었고, 응답 시간만 봤다면 통과했을 것입니다.
- **기준을 고칠 때는 요청에 "확인 선언 변경 허용"을 켭니다.** 켜지 않으면 선언을 고치는 요청도 고치기 전의 선언으로 검증됩니다. 아래 [확인 선언을 고칠 때](#확인-선언을-고칠-때)를 보세요.
- 서비스를 다시 띄운 직후에는 느리게 나옵니다(실제 세션에서 같은 확인이 재시작 직후 p95 187.8ms, 다음 시도 37.1ms). `warmup`으로 줄일 수 있습니다.
- `warmup`은 상태를 바꾸는 요청이면 준비 요청도 상태를 바꿉니다(재고가 줄어드는 주문 등).
- 로컬 Docker 제공자에서만 됩니다. 다른 제공자는 없습니다(kubernetes는 ADR-221로 지움).
- `path`에는 공백·줄바꿈·비ASCII 문자를 쓸 수 없습니다(퍼센트 인코딩해서 적습니다).

### 확인 선언을 고칠 때

게이트는 **요청을 시작할 때의 선언**으로 돕니다. 에이전트가 실행 도중에 `tests`·`pageChecks`·`loadChecks` 같은 확인을 지우거나 느슨하게 고쳐 통과하는 일을 막으려는 것입니다(ADR-159). 실행 중에 바뀐 선언은 체크포인트가 만들어진 뒤 다음 요청부터 쓰입니다.

그래서 **지금 실패하는 선언**(서비스가 지킬 수 없는 응답 시간 기준, 화면에서 사라진 글자 등)은 그냥 고쳐 달라고 하면 고쳐지지 않습니다. 고치는 요청도 옛 선언으로 검증돼 실패하고 되돌려집니다. 이럴 때는 "확인 선언 변경 허용"을 켜고 요청합니다(ADR-164). desk에서는 세션 자세히(`Ctrl-b i`)의 `c`로 "다음 요청 하나"에 켜거나, 새 요청(`Ctrl-b n`)의 `Ctrl-t`로 첫 요청에 켭니다. 켠 뒤 처음 시작하는 만들기 실행이 가져가며 꺼집니다.

| | 내용 |
|---|---|
| 켜면 | 게이트가 검증할 때 `studio.yaml`을 다시 읽어, 이번 실행에서 바뀐 확인 선언으로 돌립니다 |
| 바뀌는 것 | `tests`·`pageChecks`·`concurrencyChecks`·`loadChecks`·`autoPageChecks`·`required` |
| 바뀌지 않는 것 | 허용 도구, 금지 명령, 보호 경로, 승인 대상, `maxChangedFiles`. 켜도 요청을 시작할 때의 것입니다 |
| 남는 기록 | 리뷰 단계에 `declared-checks` 확인으로 "추가 · 삭제 · 변경"이 선언의 이름으로 남고, 체크포인트 본문에도 실립니다 |
| 범위 | 그 요청 하나. 보낸 뒤에는 꺼집니다 |

- 켠 요청에서는 에이전트가 요청하지 않은 확인까지 지우거나 고칠 수 있습니다. 막지 않는 대신 바뀐 것을 모두 적으므로, 대화의 `declared-checks` 줄을 읽어 보세요.
- 켰는데 `studio.yaml`의 형식이 틀리면 옛 선언으로 통과시키지 않고 실패로 알립니다.
- 켜지 않은 요청에서 에이전트가 선언을 고쳤고 검증이 실패하면, 게이트가 에이전트에게 "되묻기 도구로 사용자에게 허용을 켜고 답해 달라고 알리라"고 안내합니다. 시도를 다 써서 되돌려졌을 때는 사유에 이 옵션이 나옵니다.
- 파일을 직접 고친 것만으로는 반영되지 않습니다. 허용을 켠 요청의 검증이 통과해 체크포인트가 생길 때 함께 반영됩니다.

### 가볍게 확인 (지움)

요청 옵션 `verify: "light"`는 채팅식 요청 경로(`POST /api/sessions/<id>/messages`)에만 있었고, 그 경로와 함께 지웠습니다(ADR-251). 세션 터미널의 턴 끝 게이트는 항상 전체 검증입니다. 옛 가볍게 확인 체크포인트의 `Workflow-Verify: light` 트레일러는 읽을 수 있습니다. E5의 측정은 [보고서](experiments.md#2026-09-29-e5-가볍게-확인)에 남아 있습니다.

### 턴 상한 (`workflow.maxTurns`)

한 요청 안에서 모델이 쓸 수 있는 턴(모델 호출) 상한입니다(ADR-131). 세션 터미널이 CLI의 텔레메트리로 모델 호출을 셉니다. 생략하면 상한을 두지 않습니다.

- **studio.yaml**: `workflow.maxTurns`(1~300 정수). 복잡한 요청이 많은 프로젝트는 올리고, 빠른 피드백이 중요한 프로젝트는 낮출 수 있습니다.
- **요청 옵션**: 채팅식 요청 경로와 함께 지웠습니다(ADR-251). studio.yaml 값만 씁니다.
- **턴 상한에 걸리면**: 그 뒤 쓰기 도구를 거절하고 정리하라고 알립니다. 턴이 끝나면 지금까지의 변경이 검증 게이트를 통과하는지 봅니다. 통과하면 체크포인트로 남기고("턴 상한에 걸렸지만 지금까지의 변경이 게이트를 통과해 체크포인트로 남깁니다" — 요청의 일부만 끝났을 수 있습니다), 통과하지 못하면 실패로 끝내 아래 '실행 실패·중단으로 되돌릴 때'와 같은 경로를 탑니다. 턴 상한이 아닌 다른 실패 사유(모델 오류·사용자 중지)에는 이 재확인을 하지 않습니다.
- **그렇게 남긴 체크포인트는 하다 만 것으로 표시됩니다**(커밋의 `Workflow-Incomplete: max_turns` 트레일러, ADR-131 덧붙임). 턴 상한은 모델이 다음 도구를 부르려는 순간에 걸리므로, 게이트가 통과했어도 요청은 끝나지 않았을 수 있습니다. 대화의 결과 줄이 "턴 상한에서 멈춤"으로 나오고, 변경 기록에 "턴 상한" 배지가 붙고, 올리기 전 미리보기가 확인 줄로 알립니다. 통과 단계 기록은 그대로입니다. 변경 내용을 확인하거나 이어서 마무리해 달라고 요청하세요.

### 실행 실패·중단으로 되돌릴 때

실행이 턴 상한·모델 오류·네트워크 끊김·게이트 실패 뒤 포기·사용자 중지로 끝나 작업 트리를 되돌리면(ADR-099·ADR-131), 그 실행이 바꾼 파일을 조용히 버리지 않습니다.

- **보관**: 되돌리기 전에 바뀐 파일을 백업합니다. 세션 기록에 "검증을 통과하지 못한 변경을 되돌렸습니다: 파일 N개"와 되돌린 변경, 백업이 있으면 되살리기 경로가 남습니다.
- **되살리기**: 되살리면 작업 트리로 그대로 돌아오지만 체크포인트가 아니라 **미검증 상태**입니다(아직 git에 커밋되지 않은 pending 변경). 다음 요청이 그 변경 위에서 이어서 작업하고 검증 게이트를 통과해야 비로소 체크포인트로 남습니다.
- **데이터베이스**: `databases`를 선언한 프로젝트는 파일과 함께 데이터베이스도 마지막 체크포인트 시점으로 되돌립니다(파일만 되돌리면 이미 적용된 마이그레이션이 DB에 남아 서비스가 기동하지 못합니다). 되살린 백업의 DB는 되돌리지 않고, 다음 요청의 검증 게이트가 서비스를 다시 띄울 때 마이그레이션을 다시 적용하게 둡니다.
- **지금 체크포인트로 되돌리기**: desk 세션 자세히(`Ctrl-b i`)의 "되돌리기"(`u`)는 지금(head) 체크포인트를 가리켜도 거부하지 않습니다. 파일은 움직일 게 없지만, 데이터베이스가 그 체크포인트 이후 어긋났을 수 있어(위 상황이 드물게 새나갔을 때) **데이터베이스만 다시 맞추는** 안전한 경로로 씁니다. 데이터베이스를 선언하지 않은 프로젝트는 지금 체크포인트를 가리키면 정말 할 일이 없어 그대로 거부합니다.

### 자가 확인 범위 (`JANGSEUNG_SELF_CHECK`)

기본은 `lean`입니다(ADR-064). 성공한 명령의 출력을 짧게 돌려줍니다. `JANGSEUNG_SELF_CHECK=full`이면 줄이지 않습니다. 확인을 되풀이하지 말라던 프롬프트는 옛 러너와 함께 지웠습니다(ADR-251). 모르는 값은 조용히 떨어뜨리지 않고 설정 오류로 알립니다.

- **명령 출력**: 성공한(종료 코드 0) `run_in_service` 출력은 800자(`LEAN_SUCCESS_OUTPUT_BUDGET`)만 돌려줍니다. 실패한 명령은 원인을 봐야 하므로 기본 예산(6,000자) 그대로입니다.
- **왜**: E6([보고서](experiments.md#2026-09-30-e6-토큰-출처-분해))에서 jangseung의 모델 호출은 그냥 Claude Code의 3.4배였고, 문맥 합의 61%가 도구 결과를 다시 읽은 양, 그중 `run_in_service`가 32.7%였습니다. 고정 문맥(시스템 프롬프트·도구 설명)은 오히려 jangseung이 작았습니다.
- **쓰이는 곳**: 세션 터미널의 CLI가 부르는 jangseung 도구 `run_in_service`. 벤치는 앞선 실험과 비교하려고 기본이 `full`이고, `--self-check lean`으로 켭니다.
- **효과**: E7([보고서](experiments.md#2026-09-30-e7-자가-확인-lean))에서 성공 9/9 대 9/9, 게이트 실패 0건 대 0건, 성공 1건당 토큰 −41.4%(짝지은 비교 p = 0.164), `run_in_service` 재읽기 −77%였습니다.
- **한계**: 레인 게이트 시간은 +64%(에이전트가 하지 않은 재시작을 게이트가 맡음). 작은 과제 3개 × 9회에서 잰 결과이고, 과제가 커지면 게이트 재시도가 늘 수 있습니다. 그때는 `full`로 되돌리세요.

### 로컬 CLI 러너의 대화 압축 기준

지웠습니다. 요청마다 지시문을 다시 보내고(ADR-165) 대화 압축 기준을 정하던(ADR-151) 러너가 없어져(ADR-251), `JANGSEUNG_CLAUDE_CODE_COMPACT_WINDOW`는 적어 두어도 아무 효과가 없습니다. 세션 터미널의 대화 압축은 CLI가 스스로 합니다.

### 바뀐 페이지 자동 확인 (`autoPageChecks`)

E1~E4 내내 반복된 원인 하나: 게이트의 화면 확인은 `pageChecks`에 적어 둔 페이지만 열어서, **이번 실행이 새로 만든 페이지가 500을 내도 게이트는 통과**했습니다(E2의 order-summary). `autoPageChecks`를 켜면 게이트가 이번 실행에서 바뀐 파일에서 Next.js 페이지를 찾아 스스로 열어 봅니다.

```yaml
workflow:
  autoPageChecks:
    service: web            # 필수. source: managed이고 템플릿이 nextjs인 서비스
    mode: http              # http(기본) | browser
    expectStatus: 200       # 기본 200
    maxPages: 5             # 1~10, 기본 5
    # 동적 세그먼트 [id]에 넣을 값. 값이 없는 세그먼트가 있는 라우트는 건너뜁니다. 실행 중에 고쳐도 같은 실행에서 바로 반영됩니다
    sampleParams: { id: "1" }
    # browser 모드에서만
    viewport: { width: 390, height: 844 }
    # 바뀐 컴포넌트·유틸·layout을 import하는 page도 엽니다(기본 켬). false면 바뀐 page 파일만 봅니다
    followImports: true
```

**찾는 규칙** (서비스 폴더 기준)

- `app/**/page.tsx|jsx|ts|js|mdx`와 `src/app/**/page.*`를 찾습니다.
- 라우트 그룹 `(marketing)`은 주소에서 빼고, 동적 세그먼트 `[id]`는 `sampleParams` 값으로 채워 엽니다(`encodeURIComponent`).
- 같은 경로를 만드는 파일이 여럿이면 하나만 열고, 경로 순으로 정렬해 `maxPages`까지만 엽니다.
- `pageChecks`에 **이미 선언한 `service`+`path`는 두 번 열지 않습니다**(건너뜀 check로 남습니다).
- **바뀐 파일이 page가 아니어도 찾습니다**(`followImports`, 기본 켬, ADR-154). `components/OrderSummary.tsx`나 `lib/format.ts`처럼 page가 아닌 소스(ts·tsx·js·jsx·mjs·mdx)가 바뀌면, 서비스 폴더의 소스를 읽어 import를 거꾸로 따라가 그 파일을 (직접 또는 몇 단계 거쳐) 쓰는 page를 엽니다. check 이름에 `web /orders/1 (자동, id 추정 · OrderSummary.tsx 변경)`처럼 어떤 파일의 변경 때문에 열었는지 붙습니다.
  - import는 상대 경로, 서비스 `tsconfig.json`/`jsconfig.json`의 `paths`·`baseUrl`(못 읽으면 `@/`를 서비스 루트와 `src/`로 시도), 재수출, 정적·동적 `import('…')`를 따라갑니다. 주석·문자열 안의 가짜 import는 무시하고, `node_modules`·`.next`·빌드 산출물과 테스트·스토리 파일은 읽지 않으며, 서비스 폴더 밖으로 나가는 경로는 따라가지 않습니다.
  - `layout`·`template`·`loading`·`error`·`not-found`가 바뀌면(또는 바뀐 파일이 그 파일에 닿으면) 그 폴더 아래의 모든 page가 후보입니다.
  - 고르는 순서: 바뀐 page 자체 → 바뀐 파일을 직접 import하는 page → 거리가 먼 page. `maxPages`를 넘으면 가까운 것부터 열고, 못 연 경로는 건너뜀 check에 적습니다.
  - 상한: 역추적 깊이 5단계, 읽는 소스 800개, 훑는 폴더 400개, 전체 10초. 넘으면 거기까지 만든 그래프로 계속하고 이유(읽은 파일 수·걸린 시간 포함)를 건너뜀 check로 남깁니다.
  - 한계: 정규식 기반 근사라 변수로 만든 동적 import·번들러 전용 별칭은 따라가지 못하고, css·json import와 `pages/` 라우터는 보지 않습니다.

**실행 중에 바뀐 값** (ADR-159): `autoPageChecks.sampleParams`와 `autoPageChecks.sampleIdFrom`은 **같은 실행에서 바로 반영됩니다.** 실패 사유가 "실제 값을 알려 달라"고 안내하면 `studio.yaml`에 넣은 직후 다음 검증이 그 값으로 엽니다(새 키는 채우고 같은 키는 새 값으로 바꿉니다). 어느 화면을 여는지는 바뀐 파일이 정하고 이 값은 어떤 id로 여는지만 정하므로 확인이 줄지 않기 때문입니다. `sampleIdFrom.service`는 관리형 서비스여야 하고, 반영한 값은 `web studio.yaml (자동, 건너뜀)` check에 적힙니다. `sampleParams`로 연 화면은 추정한 id가 아니므로 `expectStatus`대로 엄격하게 판정합니다. **그 밖의 설정**(`service`, `mode`, `maxPages`, `followImports`, `dynamicRouteProbe`, `expectStatus`, 선언한 `pageChecks`·`tests` 등)은 실행을 시작할 때의 값으로 고정되어 다음 요청부터 적용됩니다. `studio.yaml`을 다시 읽지 못하면(형식 오류 등) 시작 때의 값으로 계속하고 그 사실이 같은 check에 남습니다.

**건너뛰는 경우** (조용히 사라지지 않고 `ok`인 check로 이유가 남습니다)

| 대상 | 이유 |
|---|---|
| `[...slug]`·`[[...slug]]` | catch-all은 열어 볼 값을 정할 수 없습니다 |
| `@modal`(병렬 라우트) | 같은 주소를 여러 파일이 나눠 그려 경로를 하나로 정할 수 없습니다 |
| `(.)`·`(..)`(인터셉트 라우트) | 화면 주소가 아닙니다 |
| `sampleParams`에 값이 없는 `[id]` | `동적 세그먼트 'id'의 값이 없습니다 — autoPageChecks.sampleParams에 넣으세요` |
| `maxPages`를 넘은 페이지 | 상한(N개)을 넘었습니다 |
| import 역추적 중 상한에 걸린 경우 | 깊이(5단계)·파일 수·폴더 수·시간 상한에서 멈췄고, 그 너머의 페이지는 확인하지 못했습니다 |
| `maxPages`를 넘은 import 역추적 후보 | 바뀐 파일마다 한 줄로 묶어 못 연 경로를 적습니다 |

**무엇을 확인하나**

- `expectStatus`(기본 200)와, `mode: browser`면 렌더링 뒤 문구·스크립트 예외·`console.error`·실패한 요청까지 `pageChecks`와 같은 규칙으로 봅니다.
- 자동으로 연 페이지에만 **Next.js 오류 화면 표지**를 추가로 봅니다. 상태 코드가 200이어도 본문에 아래 문구가 있으면 실패입니다.
  - `Application error: a server-side exception has occurred` (서버 컴포넌트 예외)
  - `Unhandled Runtime Error` (클라이언트 예외, 개발 오버레이)
  - `This page could not be found` (Next.js 404 화면. `expectStatus: 404`일 때는 실패로 보지 않습니다)
- 실패하면 `자동 페이지 /orders: HTTP 500 (기대 200)`처럼 경로를 앞에 붙입니다. 그래서 실패 서명이 선언한 `pageChecks`의 실패와 갈리고, 조율(S5) 게시판에서도 어느 페이지였는지 보입니다.

**한계**

- **작업 분해의 레인 게이트에서 켜면 통과하기 어렵습니다.** 레인은 자기 샌드박스만 보므로, web 레인이 자기 샌드박스에 없는 api를 부르는 페이지를 열면 실패합니다(전체 스택은 통합 게이트에만 있습니다). 전체 스택이 있는 **일반 세션과 통합 게이트용**입니다.
- `page` 파일만 봅니다. 같은 폴더의 `layout`·`loading`·`error`만 바뀐 경우는 열지 않습니다(그 폴더에 페이지가 있는지 작업 공간에서 싸게 알 방법이 없고, 그런 변경은 대개 `page`도 함께 바뀝니다).
- `app` 라우터만 봅니다. `pages` 라우터는 다루지 않습니다.
- **예제 `examples/orders`에는 켜지 않았습니다.** E1~E4와 같은 조건에서 비교할 수 없게 되기 때문입니다.

### api 값 확인 (`expectFromApi`)

`pageChecks` 항목에 `expectFromApi`를 적으면, 게이트가 **api를 먼저 불러** `jsonPath` 값(문자열·숫자)을 꺼내고, 그 값이 화면 글자에 있는지 확인합니다. 화면이 다른 필드 이름·모양을 읽고 있는 불일치를, 사람이 값을 미리 적지 않고도 잡습니다(E2에서 레인 경계의 필드 이름 불일치가 통합 게이트를 그대로 통과한 것을 보강, [#124](https://github.com/ai-workkit/jangseung/issues/124)).

**필드 이름을 정한 계약이 있을 때 씁니다.** 요구가 필드 이름을 정하지 않아 api와 화면이 일관되게 다른 이름을 써도 정상인 경우에는, `expectText`·`expectAnyText`로 화면에 보이는 샘플 값을 확인하는 편이 맞습니다(`expectFromApi`는 그 이름의 값이 없으면 실패합니다).

```yaml
pageChecks:
  - service: web
    path: /orders
    expectFromApi: { service: api, path: /api/orders, jsonPath: "$[0].customerName" }
```

- `service`(필수) — 값을 꺼낼 api 서비스. 모호함을 없애려고 생략을 두지 않습니다. `source: managed` 서비스여야 합니다.
- `path`(필수) — 그 api의 경로(페이지 경로가 아님). `ready.path`와 같은 규칙으로 `//host`를 거부합니다.
- `jsonPath`(필수) — 응답 JSON에서 꺼낼 값. **`$.a.b`와 `$[0].a`, `$.items[0].qty` 정도만** 지원합니다(필터·와일드카드·함수 없음).
- `mode`의 `http`·`browser` **둘 다**에서 씁니다. `http`는 응답 본문에서, `browser`는 렌더링된 글자에서 값을 찾습니다(`expectText`를 보는 같은 위치).

게이트는 이 순서로 확인합니다: ① api 호출 → ② 값 꺼내기 → ③ 페이지 열기 → ④ 값 포함 확인. ②까지 실패하면 페이지를 열지 않습니다. 실패 문구는 에이전트가 그대로 보고 고칠 수 있게 구체적으로 남깁니다.

- api가 2xx가 아님: `api GET /api/orders가 HTTP 500을 돌려줬습니다`
- 응답에 값이 없음: `api 응답에 $[0].customerName이 없습니다. 응답 앞부분: {…}`
- 값이 객체·배열·빈 문자열(확인 설정 오류): `$[0].statusCounts는 배열입니다. 화면에 그려질 문자열·숫자 값을 가리키세요`
- 화면에 없음: `api의 $[0].customerName 값 '홍길동'이 /orders 화면에 없습니다 — 화면이 다른 필드 이름을 읽고 있을 수 있습니다`

숫자는 원문과 천 단위 구분 표기(`12,000`)를 둘 다 인정합니다. 실패는 `browser_check` 단계 실패로 기록되고, 실패 서명도 확인 종류(api 상태·화면에 없음 등)별로 구분됩니다.

한계:

- **값 하나만 봅니다.** `jsonPath`가 가리키는 값 하나만 확인하므로, 목록의 다른 항목이나 다른 필드가 어긋나는 것은 잡지 못합니다.
- **`jsonPath` 범위가 좁습니다.** 필터·와일드카드·함수는 없습니다. 정확한 경로를 적어야 합니다.
- **캐시된 화면은 잡지 못합니다.** 확인은 지금 요청의 응답/렌더링만 봅니다. 페이지나 api가 캐시·CDN에 오래 남아 있으면 확인 시점의 결과를 봅니다.

`studio workflow <프로젝트>`로 실제로 강제할 단계와 검사를 확인할 수 있습니다.

`mode: browser`는 스튜디오 서버가 도는 호스트에서 Chromium을 띄웁니다. Playwright가 내려받은 Chromium을 먼저 쓰고, 없으면 설치된 Chrome을 쓰며, `JANGSEUNG_BROWSER_EXECUTABLE`로 실행 파일을 지정할 수 있습니다. 어느 것도 없으면 검사는 통과가 아니라 실패로 끝납니다. 스튜디오를 브라우저가 없는 컨테이너 이미지로 운영한다면 `http` 모드를 쓰거나 이미지에 Chromium을 넣어야 합니다.

## 모델 설정 (ADR-075)

```yaml
models:
  review: opus
```

| 필드 | 설명 |
|---|---|
| `models.review` | AI 리뷰를 맡는 모델. claude-code 백엔드는 Claude Code에 넘기는 모델 이름(예: `opus`), api 백엔드는 모델 레지스트리 id입니다. 생략하면 `JANGSEUNG_REVIEW_MODEL`을 보고, 그것도 없으면 지금처럼 Claude Code는 CLI 기본 모델, API 모드는 라우터가 고릅니다. 리뷰를 돌릴 때 따로 고른 리뷰어가 이 값보다 먼저입니다. Claude Code·API 모드에서만 씁니다(다른 백엔드는 AI 리뷰 경로가 없습니다) |

`models.plan`·`models.execute`(계획-실행 분리)는 채팅 경로와 함께 그 동작을 지웠습니다. 옛 `studio.yaml`이 검증을 통과하도록 필드는 받지만 읽는 코드가 없어 아무 효과가 없습니다. 자세한 동작은 [운영 문서](operations.md)의 "모델 설정과 CLI 러너"를 보세요.

## 체크포인트 커밋 제목 (ADR-080)

```yaml
checkpoints:
  conventionalCommits: false
```

| 필드 | 설명 |
|---|---|
| `checkpoints.conventionalCommits` | 기본 `true`. 체크포인트 커밋 제목을 요청 글과 바뀐 파일에서 conventional commit 형식(`feat`/`fix`/`test`/`docs`/`refactor`/`chore` 접두어 + 72자 이내 한국어 요약)으로 만듭니다. `false`로 끄면 예전처럼 `요청: <요청 글>` 형식을 그대로 씁니다 |

사내 저장소가 이미 다른 커밋 메시지 규칙을 강제한다면 꺼서 기존 형식을 유지할 수 있습니다. 올리기 전 점검(desk 세션 자세히의 올리기 탭)이 이 제목 규칙을 포함해 커밋 기록·요구사항·테스트·README·시드·비밀 값을 점검합니다.

## 폴더 열기가 만드는 workflow.tests (ADR-133)

폴더 열기(ADR-067)가 서비스를 감지할 때, 서비스 폴더에서 테스트 명령도 함께 찾아 생성 `studio.yaml`의 `workflow.tests`에 기본으로 넣습니다. 넣을지 말지는 템플릿마다 다릅니다:

| 템플릿 | 찾는 조건 | 만드는 명령 |
|---|---|---|
| Spring Boot(Gradle) | 항상 | 래퍼가 서비스 폴더 자신에 있으면 `./gradlew test --no-daemon --console=plain --project-cache-dir /tmp/gradle-test-cache`(`maxAttempts: 2`). 래퍼가 저장소 루트 같은 상위 폴더에 있으면(실제 저장소에서 흔한 구조, ADR-128) 그 폴더로 `cd`한 뒤 `-p`로 서비스 폴더를 가리킵니다. 래퍼가 전혀 없으면 이미지에 든 `gradle` 도구를 씁니다 |
| Spring Boot(Maven) | 항상 | 같은 래퍼 경로 규칙으로 `./mvnw test`(상위 래퍼면 `-f`로 가리킴). Gradle과 달리 캐시 잠금 문제가 보고되지 않아 재시도를 더하지 않습니다 |
| Next.js·Vite | `package.json`에 `test` 스크립트가 있을 때만 | `{pnpm|yarn|npm} run test` |
| FastAPI | `requirements.txt`·`pyproject.toml`에 `pytest` 의존성이 있을 때만 | `pytest` |

Gradle 테스트가 `--project-cache-dir`로 별도 캐시를 쓰는 이유는 개발 서버(`bootRun`)가 기본 프로젝트 캐시(`.gradle`)를 계속 쓰고 있어, 같은 캐시를 테스트가 또 열면 잠금이 부딪히기 때문입니다([`examples/orders/studio.yaml`](../examples/orders/studio.yaml)의 `api-unit`과 같은 생각입니다).

테스트 명령을 넣을 때마다 그 서비스의 `# 확인:` 메모에 "게이트가 이 테스트를 test 단계에서 돌립니다. 너무 느리거나 외부 의존(Testcontainers 등)이 있으면 studio.yaml의 workflow.tests에서 좁히거나 지우세요"가 함께 남습니다. 실제로 테스트가 Testcontainers처럼 도커를 더 띄우려 하면(도커-인-도커) 샌드박스 안에는 도커 소켓이 없어 실패할 수 있습니다 — 통합 테스트를 JUnit 태그나 별도 소스셋으로 분리해 기본 `test`/`pytest` 태스크에서 빠지게 해 두면(흔한 Gradle·Spring 관례) 이 문제를 피할 수 있습니다. 느리거나 외부 의존이 있는 테스트는 생성된 `workflow.tests` 항목을 직접 지우거나 명령을 좁혀서 쓰세요.

찾은 테스트 명령이 하나도 없으면(예: `test` 스크립트가 없는 Next.js 단일 서비스 프로젝트) `workflow.tests` 자체를 만들지 않고, `required`를 선언하지 않은 한 게이트는 `test` 단계를 건너뜁니다(위 '팀 워크플로'의 `workflowStages()` 규칙과 같습니다). "생성 파일 다시 만들기"(ADR-101)를 돌리면 이 규칙으로 `workflow.tests`를 다시 계산합니다.

기본 서비스 선택(ADR-083)에서 빠진 서비스(`defaultSelected: false`, 같은 서비스 폴더 하위의 또 다른 빌드 — 예: pay의 `commerce/consumer-app`)는 테스트 명령을 찾아도 `workflow.tests`에는 넣지 않습니다. 그 서비스의 컨테이너 자체가 기본으로 뜨지 않아, 넣으면 게이트가 뜨지도 않은 컨테이너에 `exec`해 test 단계가 항상 실패하기 때문입니다. 서비스를 선택에서 켰다면 그 서비스의 `# 확인:` 메모에 적힌 명령을 `workflow.tests`에 직접 추가하세요.

## 모노레포

```yaml
repository:
  monorepo: true
```

프로젝트가 Git 저장소의 하위 폴더일 때만 명시적으로 켭니다. jangseung은 상위 저장소 전체를 복제하되 서비스와 게이트 경로는 프로젝트 기준으로 보여 줍니다.

## 전체 예제

실행 가능한 구성은 [`examples/orders/studio.yaml`](../examples/orders/studio.yaml)과 [`examples/orders/compose.yaml`](../examples/orders/compose.yaml)을 함께 참고하세요. 스키마의 최종 기준은 [`packages/spec/src/schema.ts`](../packages/spec/src/schema.ts)입니다.
