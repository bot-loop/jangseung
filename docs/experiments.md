# 실험·조사 기록

결정 전에 측정이 필요했던 일의 결과를 날짜순으로 모은 문서임. 가설이 틀린 결과도 남김. 실험 절 64개와 조사 절 7개로 이루어짐. 절 하나는 보고서 하나를 줄인 것이고 원문은 git 기록에 남아 있음.

- 기능이 실제로 나아졌는지는 같은 과제를 반복 실행해서만 주장함.
- 가설은 실행 전에 이슈에 적고 성공 비교는 Fisher 정확 검정으로 판정함.
- 과제는 예제(Spring Boot api + Next.js web)의 작은 과제이고 로컬 Claude Code 구독으로 돌렸음.
- 비용은 청구가 아니라 공식 단가로 환산한 추정치임.
- 새 실험은 이 문서 맨 아래에 절 하나를 더함. 절의 항목은 [실험 보고서 양식](templates/experiment-report.md)의 목적·방법·결과·결론·한계를 따름.
- 원자료(csv·json·스크립트)는 [experiments/data](experiments/data/) 폴더에 있음.

## 목차

- [조사 2026-09-25 지식 공유와 모델 교체](#조사-2026-09-25-지식-공유와-모델-교체)
- [2026-09-29 E1 격리 병렬 기준선](#2026-09-29-e1-격리-병렬-기준선)
- [2026-09-29 E2 조율 전략 S2~S5](#2026-09-29-e2-조율-전략-s2s5)
- [2026-09-29 E3 기준선·예산·승격](#2026-09-29-e3-기준선예산승격)
- [2026-09-29 E4 수리·승격·모델 계약](#2026-09-29-e4-수리승격모델-계약)
- [2026-09-29 E5 가볍게 확인](#2026-09-29-e5-가볍게-확인)
- [조사 2026-09-29 여러 에이전트 관리 도구](#조사-2026-09-29-여러-에이전트-관리-도구)
- [조사 2026-09-29 부하 동시성 테스트](#조사-2026-09-29-부하-동시성-테스트)
- [2026-09-30 E6 토큰 출처 분해](#2026-09-30-e6-토큰-출처-분해)
- [2026-09-30 E7 자가 확인 lean](#2026-09-30-e7-자가-확인-lean)
- [2026-09-30 E8 계획 실행 분리](#2026-09-30-e8-계획-실행-분리)
- [조사 2026-09-30 PR 중심 에이전트 흐름](#조사-2026-09-30-pr-중심-에이전트-흐름)
- [조사 2026-09-30 에이전트 토큰 줄이기](#조사-2026-09-30-에이전트-토큰-줄이기)
- [2026-10-01 E9 좁힌 계획의 분리 실행](#2026-10-01-e9-좁힌-계획의-분리-실행)
- [2026-10-05 E11 게시판 topology](#2026-10-05-e11-게시판-topology)
- [2026-10-07 E10 자동 모델 선택](#2026-10-07-e10-자동-모델-선택)
- [2026-10-07 E12 혼합 런타임 게시판](#2026-10-07-e12-혼합-런타임-게시판)
- [2026-10-08 E13 공유 범위 비교](#2026-10-08-e13-공유-범위-비교)
- [2026-10-10 E14 실행 시간 분해](#2026-10-10-e14-실행-시간-분해)
- [2026-10-11 E15 테스트 함께 건네기](#2026-10-11-e15-테스트-함께-건네기)
- [2026-10-11 E16 요청 시작 문맥](#2026-10-11-e16-요청-시작-문맥)
- [2026-10-11 E17 관문 러너 대 러너](#2026-10-11-e17-관문-러너-대-러너)
- [조사 2026-10-12 빅테크 문서 관리 실무](#조사-2026-10-12-빅테크-문서-관리-실무)
- [2026-10-12 E18 다시 손댄 요청 세기](#2026-10-12-e18-다시-손댄-요청-세기)
- [조사 2026-10-16 도메인 범위와 ML 검증](#조사-2026-10-16-도메인-범위와-ml-검증)
- [2026-10-27 컨테이너 터미널 한글](#2026-10-27-컨테이너-터미널-한글)
- [2026-10-27 E15 T2 재측정](#2026-10-27-e15-t2-재측정)
- [2026-10-27 E16-b 미리 압축](#2026-10-27-e16-b-미리-압축)
- [2026-10-27 실제 Claude desk 1차](#2026-10-27-실제-claude-desk-1차)
- [2026-10-27 #765 백그라운드 프로세스](#2026-10-27-765-백그라운드-프로세스)
- [2026-10-28 E1-b Codex 재현](#2026-10-28-e1-b-codex-재현)
- [2026-10-28 Codex 실측](#2026-10-28-codex-실측)
- [2026-10-28 Codex 터미널](#2026-10-28-codex-터미널)
- [2026-10-30 실제 Claude desk 2차](#2026-10-30-실제-claude-desk-2차)
- [2026-11-11 A4b 컨테이너 사후 확인](#2026-11-11-a4b-컨테이너-사후-확인)
- [2026-11-11 Rust 앞단 실제 세션](#2026-11-11-rust-앞단-실제-세션)
- [2026-11-12 A2 체크포인트 원격](#2026-11-12-a2-체크포인트-원격)
- [2026-11-12 A4c-1 만들기 반복](#2026-11-12-a4c-1-만들기-반복)
- [2026-11-12 A4c-2 반영·알림·포트](#2026-11-12-a4c-2-반영알림포트)
- [2026-11-12 A4c-3a 준비 확인·복구](#2026-11-12-a4c-3a-준비-확인복구)
- [2026-11-12 A4c-3b 스냅샷](#2026-11-12-a4c-3b-스냅샷)
- [2026-11-12 A4c-3c 끝맺음](#2026-11-12-a4c-3c-끝맺음)
- [2026-11-14 A5a 게이트 조율](#2026-11-14-a5a-게이트-조율)
- [2026-11-14 A5b-1 게이트 check 상태 기계](#2026-11-14-a5b-1-게이트-check-상태-기계)
- [2026-11-14 A5b-2 선언한 검사 실행](#2026-11-14-a5b-2-선언한-검사-실행)
- [2026-11-14 A5c-1 화면 확인 판정](#2026-11-14-a5c-1-화면-확인-판정)
- [2026-11-14 A5c-2 자동 화면 고르기](#2026-11-14-a5c-2-자동-화면-고르기)
- [2026-11-15 A6c-3 Rust 화면 확인 러너](#2026-11-15-a6c-3-rust-화면-확인-러너)
- [2026-11-15 ADR-200 실험 기능 없이 연 터미널](#2026-11-15-adr-200-실험-기능-없이-연-터미널)
- [2026-11-16 A7a Rust 훅 서버 전송](#2026-11-16-a7a-rust-훅-서버-전송)
- [2026-11-16 A7b Rust MCP 도구 서버](#2026-11-16-a7b-rust-mcp-도구-서버)
- [2026-11-16 A8b Rust 러너 코어 메시지 루프](#2026-11-16-a8b-rust-러너-코어-메시지-루프)
- [2026-11-16 B1b 세션 저장 Rust Persister](#2026-11-16-b1b-세션-저장-rust-persister)
- [2026-11-16 B2a 세션 지우기 폴더 보호](#2026-11-16-b2a-세션-지우기-폴더-보호)
- [2026-11-16 B2b 세션 상태 수명 코어](#2026-11-16-b2b-세션-상태-수명-코어)
- [2026-11-16 B2c 세션 만들기 순서](#2026-11-16-b2c-세션-만들기-순서)
- [2026-11-16 B3a 실행 점유 실측](#2026-11-16-b3a-실행-점유-실측)
- [2026-11-16 B3b 실행 끝 결정 실측](#2026-11-16-b3b-실행-끝-결정-실측)
- [2026-11-16 B3c 토큰 한도 실측](#2026-11-16-b3c-토큰-한도-실측)
- [2026-11-16 B4a 터미널 닫기 실측](#2026-11-16-b4a-터미널-닫기-실측)
- [2026-11-16 B4b 요청 시작과 쓰기 직전 판정](#2026-11-16-b4b-요청-시작과-쓰기-직전-판정)
- [2026-11-17 B4c 터미널 턴 끝 판정](#2026-11-17-b4c-터미널-턴-끝-판정)
- [2026-11-17 B4d 고치기 전 시험 출력](#2026-11-17-b4d-고치기-전-시험-출력)
- [2026-11-18 B4d 사용량 귀속 실측](#2026-11-18-b4d-사용량-귀속-실측)
- [2026-11-18 B5a 읽기만 요청 분류](#2026-11-18-b5a-읽기만-요청-분류)
- [2026-11-18 B5b 텔레메트리 입력 실측](#2026-11-18-b5b-텔레메트리-입력-실측)
- [2026-11-18 B5c 턴 끝 나머지 통과와 소진](#2026-11-18-b5c-턴-끝-나머지-통과와-소진)
- [2026-11-18 B5d Git 맞추기 실측](#2026-11-18-b5d-git-맞추기-실측)
- [2026-11-18 B5e 터미널 감시 실측](#2026-11-18-b5e-터미널-감시-실측)
- [2026-11-18 StopFailure 실행 닫기](#2026-11-18-stopfailure-실행-닫기)
- [2026-12-18 진짜 claude QA: 시작 창 키·관문 토큰·자동 업데이트](#2026-12-18-진짜-claude-qa-시작-창-키관문-토큰자동-업데이트)

## 조사 2026-09-25 지식 공유와 모델 교체

- **질문:** 에이전트끼리 적당한 양의 지식만 공유해 새 탐색은 줄이지 않고 실패만 줄이는가, 가벼운 통신 도구를 따로 만들 가치가 있는가, 작업 도중 싼 모델로 바꾸면 더 싸고 빠른가. 검토 문서이고 결정은 실험 E1(#45) 결과를 본 뒤 ADR로 남김. 관련 추적 #42, 측정 도구 #44·#49, Codex 백엔드 #48
- **핵심 결론(판정):** 1번 지식 공유는 가장 가치 있어 중심 문제로 삼음. 2번 통신 도구는 따로 내세우지 않고 1번을 실험하는 수단으로 둠(가치는 전송이 아니라 통과 규칙에 있음). 3번 모델 교체는 1번 다음 순서. 세 문장 모두 지금은 주장이 아니라 가설이고 지표로 재기 전에는 "실패만 줄였다"·"더 싸고 빨랐다"를 쓰지 않음
- **핵심 결론(공유):** 공유의 방향이 목적에 따라 반대임. 작업 분해 병렬 레인(ADR-051)은 맞물리기, Agent Fleet 후보(ADR-048)는 독립, 같은 세션 게이트 재시도는 같은 실패 반복 방지. 넘기는 것은 인터페이스 계약(산출물 참조), 검증기가 만든 실패 서명, 환경 사실. 넘기지 않는 것은 풀이·diff·대화 기록, 모델의 추측, Fleet 후보 사이 구현 내용
- **핵심 결론(가설):** H4는 실패 서명과 인터페이스 계약만 공유하면 통합 실패와 같은 실패 서명의 반복이 줄고 레인이 읽는 파일 수와 Fleet 후보 사이 차이는 줄지 않으며 공유 비용은 레인당 입력 토큰 기준 X% 이하라는 것. X는 E1 기준선을 본 뒤 정함. 실험 전략은 S2 계약 먼저, S3 게시판(비교군), S5 실패 서명만(신규), S4 통합 후 수리(대조군)를 S0·S1 기준선에 더함
- **핵심 결론(통신 도구):** A2A는 서로 다른 조직·프레임워크 사이용이고 레인은 같은 프로세스·같은 신뢰 경계라 발견·인증·전송이 필요 없음. MCP는 에이전트와 도구 사이용. 최소 설계는 추가만 가능한 파일 하나와 도구 `post_note(kind, body, refs)`·`read_notes(kinds?)`, 종류 `contract`·`failure`·`fact`, 메모 2KB 상한, pull 방식이고 `failure`는 모델이 아니라 검증기가 씀. "프로토콜을 만들었다"는 표현은 쓰지 않음
- **핵심 결론(모델 교체):** 패턴은 이미 알려져 있음(Aider architect/editor, Claude Code opusplan, FrugalGPT 등). 다만 한 작업 도중 교체를 같은 과제로 잰 수치는 조사 범위에서 찾지 못함. 이 저장소에는 게이트 실패가 N번 반복될 때 승격하는 B 방식(cascade형)이 자연스러움. 비용은 모델마다 따로인 프롬프트 캐시 손실, 넘기는 내용의 품질, 승격 임계치 N. H5는 싼 모델로 시작해 같은 실패 서명이 두 번 나오면 승격하는 방식이 API 단가 환산 비용은 낮고 통합 성공 건수는 같다는 것
- **출처(핵심):** https://www.anthropic.com/engineering/multi-agent-research-system (멀티 에이전트는 채팅의 약 15배 토큰, BrowseComp 성능 분산의 약 80%를 토큰 사용량이 설명) · https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents (하위 에이전트 요약 1,000~2,000토큰) · https://cognition.com/blog/dont-build-multi-agents · https://cognition.com/blog/multi-agents-working · https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus · https://www.langchain.com/blog/how-and-when-to-build-multi-agent-systems · https://www.langchain.com/blog/context-engineering-for-agents
- **출처(통신·교체):** https://a2a-protocol.org/latest/topics/what-is-a2a/ · https://a2a-protocol.org/latest/topics/a2a-and-mcp/ · https://aider.chat/2024/09/26/architect.html (o1-preview + o1-mini 85.0%, 자체 133문항) · https://code.claude.com/docs/en/model-config · https://code.claude.com/docs/en/sub-agents · https://cursor.com/blog/instant-apply (약 1,000 tok/s, 약 13배) · https://arxiv.org/abs/2305.05176 (FrugalGPT, 최대 98% 절감) · https://www.lmsys.org/blog/2024-07-01-routellm/ · https://platform.claude.com/docs/en/build-with-claude/prompt-caching
- **출처(연구·요약만 확인한 것):** https://arxiv.org/abs/2503.13657 (MAST, 실패 1,600여 건 중 에이전트 간 불일치 36.94%) · https://arxiv.org/html/2604.18005v2 (긴밀한 조율일수록 다양성 감소, 단일 논문·재현 미확인) · https://arxiv.org/abs/2303.11366 · https://arxiv.org/abs/2409.07429 · https://arxiv.org/abs/2310.12963 · https://arxiv.org/pdf/2609.01345 · https://cognition.com/blog/swe-grep · https://aws.amazon.com/blogs/machine-learning/use-amazon-bedrock-intelligent-prompt-routing-for-cost-and-latency-benefits/ (Anthropic 계열 평균 56% 절감) · https://learn.microsoft.com/en-us/agent-framework/journey/agent-to-agent · https://microsoft.github.io/autogen/stable//user-guide/core-user-guide/core-concepts/topic-and-subscription.html. 원문은 직접 확인과 요약·초록만 확인을 구분했고 요약만 본 수치는 인용 전에 원문과 대조해야 함
- **한계:** 위 모델 교체 수치는 각 벤치마크·모델 조합에 묶인 값이라 이 저장소의 기대 절감률로 옮겨 쓰지 않음. 레인 사이 실패 공유와 공유 바이트 대 통합 실패 곡선은 "찾지 못했다"이지 "없다"가 아님. 구독 아래에서는 비용을 API 단가 환산 추정치로만 적고 모델별 한도 실행은 `rate_limited`로 분류하며(#49) 로컬 러너는 `modelMs` = 0이라 "더 빠르다"는 벽시계로만 말함
- **한계:** 세 문장을 ML 파이프라인 이야기로 읽는 다른 해석(7절)이 있어 원래 말한 사람에게 확인할 가치가 있음. 이 절의 ML 쪽 서술은 출처를 확인하지 않은 일반 설명이고 b-studio에서 이어 가려면 첫 번째 해석(결정론적 검증기)이 맞음. 제안 순서의 시간 예상(E1 기계 시간 2~5시간 등)은 E1 결과가 나오면 다시 적음

## 2026-09-29 E1 격리 병렬 기준선
- **목적:** H1(S1 격리 병렬에서 인터페이스로 엮인 과제는 통합이 실패함)과 H2(S0 직렬화는 성공이 더 많지만 종단 시간과 뒤 작업 입력 토큰이 커짐)를 확인함. 관련 이슈 [#45](https://github.com/dj258255/jangseung/issues/45)(추적 [#42](https://github.com/dj258255/jangseung/issues/42)). 판정 규칙은 H1이 맞으면 M3에서 조율 전략 S2~S5 비교, 틀리면 "중앙 조율로 충분"을 결정으로 남기고 M3 생략임.
- **방법:** 고정 과제 4개(엮인 과제 `orders-list`·`order-detail`·`order-summary`, 독립 과제 `independent`) × 전략 2개(S0 한 레인 직렬, S1 두 레인 동시·공유 없음) × 3회 = 24회. 로컬 Claude Code 구독(Claude Max)의 `claude-sonnet-5`, 고정 계획. macOS, colima VM 6GiB. 커밋 [88187b2](https://github.com/dj258255/jangseung/commit/88187b2). 명령 `pnpm bench:coordination --backend claude-code --model sonnet --repeats 3 --on-rate-limit wait --rate-limit-wait-minutes 30 --out ~/.cache/b-studio/bench/coordination/e1`. 계획과 다른 점은 #45가 가정한 OpenAI 호환 저가 모델 대신 09-24에 로컬 구독 CLI로 바꾼 것임.
- **결과:** 엮인 과제 S0 9/9 대 S1 4/9(Fisher 정확 검정 양측 p = 0.029). 독립 과제는 두 전략 모두 3/3. 종단 중앙값은 S1 257.8초 대 S0 275.9초로 18초(7%) 차이였고 캐시 읽기 합은 S0 5,534,855 대 S1 2,921,344임. S1 실패 5건은 필드 이름 불일치 4건(`amount` 대 `totalAmount`, `statusCounts` 대 `orderCountsByStatus`, `deliveryNote` 대 `deliveryMemo`)과 모양 불일치 1건(객체 배열 대 맵)이었음. **실패 5건 모두 계획이 `done`인 상태, 즉 통합 게이트를 통과**했고 인수 검사에서만 드러남. `order-detail` 실패는 상태 200에 "메모 없음"을 그렸음.
- **결론:** H1은 이 조건에서 확인됨. H2는 일부만 확인됨(S0의 성공이 많고 뒤 작업 입력이 커짐. 캐시 읽기 합 1.9배, `order-detail` 최대 컨텍스트 86,559 대 30,295. 종단 시간 차이는 7%). 판정 규칙에 따라 M3(E2)를 진행함. 게이트에 레인 경계를 넘는 확인이 없는 점 자체가 결함이며 [ADR-051](decisions.md) 보강 절에 적음.
- **한계:** 이 저장소 예제(Spring Boot api와 Next.js web)·`claude-sonnet-5`·필드 이름이 요청에 없는 작은 과제 3개·조합마다 3회에서만 확인함. 모델이 더 강해져 약한 모델에서는 실패가 더 많을 수 있음. 요청에 영어 필드 이름을 적은 경우는 재지 않음. `meta.json`의 `gitCommit`은 벤치가 커밋을 끝날 때 읽어 `3d57b13`으로 적혀 있음(시작 시 읽도록 고침). 도구 호출 기록과 코드 사본은 저장소에 올리지 않음.
- [e1 결과 CSV](experiments/data/2026-09-29-e1-results.csv)
- **다른 문서가 인용하는 값:** 24회의 종단 합 104.7분(원문). 남은 컨테이너 0건, 한도 대기 0건.

## 2026-09-29 E2 조율 전략 S2~S5
- **목적:** E1의 엮인 과제 통합 실패를 조율 전략이 줄이는지 확인함([#84](https://github.com/dj258255/jangseung/issues/84), 추적 [#42](https://github.com/dj258255/jangseung/issues/42), 구현 [#76](https://github.com/dj258255/jangseung/pull/76)). 사전 가설은 H3(S2 계약 먼저 8/9 이상)·H4(S3 게시판은 S1보다 많고 S2보다 적음)·H5(S4 통합 후 수리는 수리가 시작되지 않아 S1과 비슷)·H6(S5 실패 서명 공유는 신호가 없어 S1과 비슷). 판정 규칙은 성공 8/9 이상이면서 종단 시간이 S1 대비 +20% 안.
- **방법:** 엮인 과제 3개 × 전략 4개(S2·S3 topology mesh·S4·S5) × 3회 = 유효 36회. `claude-sonnet-5`, 로컬 Claude Code 구독, 고정 계획. S2 계약 문장은 과제 정의에 사람이 써 둔 것임. 26회는 [1246d04](https://github.com/dj258255/jangseung/commit/1246d04) 나머지 10회는 환경 수정 [#121](https://github.com/dj258255/jangseung/pull/121)만 얹은 aaae675에서 실행함. 기준선 S0·S1은 E1 결과를 씀.
- **결과:** 성공은 S0 9/9, S1 4/9, S2 9/9, S3 8/9, S4 5/9(수리 시도 0), S5 8/9(게시 0)임. 종단 중앙값은 S2 238.9초 대 S1 257.8초. Fisher 정확 검정 양측 p는 S2 9/9 대 S1 4/9(사전 가설 비교) 0.029, S2+S3 17/18 대 S1+S4 9/18(사후 묶음) 0.007, 17/18 대 17/27(사후) 0.031, S2 9/9 대 S1+S4 9/18 0.012, S3 8/9 대 S1+S4 0.091, S5 8/9 대 S1+S4 0.091, S2 대 S5 1.0임. 코드를 보관한 실패 4건은 모두 레인 경계의 계약 불일치였음(예 S4의 맵 대 배열, S5의 `shippingNote` 대 `deliveryMemo`).
- **결론:** H3 확인. H4 대체로 확인(S3 8/9는 S2와도 S5와도 구별되지 않음). H5 확인(S4 수리 0회). H6은 부분 반증(게시 0은 예측대로인데 성공은 S1과 비슷하지 않았고 원인은 모름). 결정은 [ADR-059](decisions.md)로 계약으로 엮인 병렬 작업은 S2 기본, S1은 독립 작업에만 씀.
- **한계:** S2 계약이 사람이 쓴 것이라 모델이 쓴 계약으로도 같은 효과인지 모름. 비교는 결과를 본 뒤 정한 사후 묶음이 포함됨. 실패가 과제에 몰려(유효 실패 6건 중 4건이 order-summary) 9회를 독립 표본으로 본 Fisher 검정은 유의성을 과하게 볼 수 있음(2026-10-16 [#704](https://github.com/dj258255/jangseung/issues/704) 덧붙임. p값은 `apps/studio/bench/coordination/stats.ts`로 다시 계산해 같았음). 나머지 실패 2건은 증거 스크립트가 엉뚱한 폴더를 골라 코드 사본을 잃어 원인이 추정임. S5 성공의 원인(변동 또는 조율 문장 효과)은 가르지 못함. 시작 무효 1회(허용 도구 목록에 `post_note`·`read_notes` 누락)와 환경 실패 2회(Maven Central 429, [트러블슈팅 45](troubleshooting.md), [#116](https://github.com/dj258255/jangseung/issues/116))는 제외하고 다시 돌림. 이 저장소 예제·작은 과제 3개·각 9회에서만 확인함.
- 다음 확인은 모델이 쓴 계약, S5 대조군(문장만 넣고 게시판은 비움), 게이트 보강, 각 20회 이상 반복임.
- [e2 결과 CSV](experiments/data/2026-09-29-e2-results.csv)

## 2026-09-29 E3 기준선·예산·승격
- **목적:** 그냥 Claude Code(P0)·도구 결과 예산을 넣은 b-studio(S0)·Haiku 시작 승격(S0-esc)을 비교함. 이슈 [#90](https://github.com/dj258255/jangseung/issues/90)(H7·H8)·[#89](https://github.com/dj258255/jangseung/issues/89)(H5)·[#87](https://github.com/dj258255/jangseung/issues/87)(H11). 가설은 H7(P0 성공 1건당 토큰이 S0-sonnet보다 적음)·H8(P0 성공이 더 적음)·H5(S0-esc 환산 비용이 낮고 성공 수는 같음)·H11(S0-sonnet 캐시 읽기 합이 E1 S0 5,534,855보다 20% 이상 적고 성공 8/9 이상).
- **방법:** 엮인 과제 3개 × 조건 3개 × 3회 = 27행. 커밋 [5a196f3](https://github.com/dj258255/jangseung/commit/5a196f3) 고정. P0는 `claude_code` 프리셋과 파일 도구만 쓰는 `claude-sonnet-5`. S0-esc는 `claude-haiku-4-5`로 시작해 `--escalate-to sonnet --escalate-after 2`. 비용은 청구가 아니라 공식 단가 환산 추정치(Sonnet 5 $2·$10·$0.20·$2.50, Haiku 4.5 $1·$5·$0.10·$1.25, 100만 토큰당). 첫 시작 2회는 무효(`nohup` 재시작, P0가 프로젝트 복사본을 고쳐 S0가 구현된 상태로 시작해 실패. [#131](https://github.com/dj258255/jangseung/issues/131)·[트러블슈팅 46](troubleshooting.md)·[#132](https://github.com/dj258255/jangseung/pull/132))라 처음부터 다시 돌림. 가짜 클라이언트 `scripted` 때문에 S0 비용이 비어 토큰 0 모델을 빼고 다시 계산함([#136](https://github.com/dj258255/jangseung/issues/136)).
- **결과:** P0 9/9·성공 1건당 토큰 217,711·$0.147·종단 100.0초. S0-sonnet 9/9·437,427·$0.221·270.0초·캐시 읽기 합 3,629,504. S0-esc 6/9·1,593,767·$0.372·452.3초·**승격 0회**(합계 $2.234, S0-sonnet $1.986보다 12% 많음). Fisher 정확 검정 P0 대 S0-sonnet p = 1.0, S0-esc 대 S0-sonnet p = 0.206. S0-esc 실패 3건은 Haiku가 브라우저에서 불러오는 화면을 만들어 서버 HTML에 `로딩 중...`만 남은 경우였고 게이트는 이를 보지 못해 통과시킴. S0-sonnet 도구 호출은 실행 한 번에 평균 33.1회였고 `run_in_service` 77·`read_file` 95 등이었음.
- **결론:** H7 확인. H8 반증(P0도 9/9, p = 1.0). H5는 판정 불가(승격 0회, 게이트가 실패를 보지 못하면 승격도 없음. ADR-060 설계가 게이트 사각지대를 물려받음). H11 확인(캐시 읽기 합이 E1 S0보다 34.4% 적고 성공 9/9. 최대 컨텍스트 중앙값 42,160에서 27,944로 −34%, 캐시 쓰기 398,622에서 229,077로 −43%, 모델 호출은 216에서 222). b-studio는 이 과제들에서 P0보다 토큰을 2배 썼고 작고 게이트가 확인할 것이 적으면 P0에 가까운 가벼운 경로가 맞음. 기본 경로는 실행해야 드러나는 실패가 있는 과제로 다시 잰 뒤 정함.
- **한계:** E1(88187b2)과 E3(5a196f3) 사이에는 도구 결과 예산 말고도 되묻기 도구·테스트 작성 기준 문구·게이트 옵션 변경이 있어 H11의 감소가 전부 예산 때문이라고 말할 수 없음. 실행해 봐야 드러나는 실패가 있는 과제는 재지 않음. 이 저장소 예제·작은 과제 3개·조건별 9회에서만 확인함.
- 다음 확인은 E4(`--integration-checks`와 함께 승격 재판정), 실행해야 드러나는 실패가 있는 과제(H8 재검증), Next.js 문서 읽기 비용임.
- [e3 결과 CSV](experiments/data/2026-09-29-e3-results.csv)
- **색인표 표기(반올림):** 성공 1건당 토큰 "약 22만"은 P0 217,711, "약 44만"은 S0-sonnet 437,427을 반올림한 표기임.

## 2026-09-29 E4 수리·승격·모델 계약
- **목적:** 통합 게이트가 실패를 볼 때 수리·승격이 일어나는지, 계획 모델이 쓴 계약도 S2처럼 동작하는지 확인함. 사전 등록 [#138](https://github.com/dj258255/jangseung/issues/138)·[#89](https://github.com/dj258255/jangseung/issues/89)(H5)·[#123](https://github.com/dj258255/jangseung/issues/123)(H9)·[#124](https://github.com/dj258255/jangseung/issues/124)(H10). H10은 E4-a에서 수리가 1회 이상 시작되고 성공이 E2 S4(5/9)보다 많음. H5'는 E4-b에서 승격이 1회 이상 일어남. H9는 E4-c 성공이 8/9 이상이고 계약 호출이 실행 토큰의 5% 미만.
- **방법:** 엮인 과제 3개 × 조건 3개 × 3회 = 27행. 커밋 [4edd75c](https://github.com/dj258255/jangseung/commit/4edd75c) 고정. 로컬 Claude Code 구독. E4-a는 S4+`--integration-checks`([#130](https://github.com/dj258255/jangseung/pull/130))+`claude-sonnet-5`. E4-b는 같은 설정에 `claude-haiku-4-5` 시작 `--escalate-to sonnet --escalate-after 2`. E4-c는 S2+`--contracts model`([#129](https://github.com/dj258255/jangseung/pull/129)). 벤치가 S4 수리를 기록하지 않아 수리 횟수는 통합 세션 도구 기록으로 되찾음([#144](https://github.com/dj258255/jangseung/pull/144)로 수정).
- **결과:** E4-a 8/9·수리 4회(수리 후 성공 3)·성공 1건당 토큰 1,014,684·$0.591·295초. E4-b 1/9·수리 5(성공 1)·승격 4·11,636,013·$4.012·615초. E4-c 9/9·295,664·$0.186·217초. 참고로 E2 S4 5/9, E3 P0 $0.147. Fisher 정확 검정 E4-a 대 E2 S4 p = 0.294, E4-c 대 E2 S2 p = 1.0, E4-b 대 E4-a p = **0.003**. 승격 4회 중 성공은 1회였고 게이트 재시도 상한이 3번이라 승격 뒤 Sonnet에게 남은 기회는 한 번. 계약 호출은 한 번에 약 3.1~3.7초·입력 약 1,300·출력 85~132 토큰으로 실행 토큰의 **0.9%**.
- **결론:** H10은 수리 시작은 확인됨(E2에서는 0회). 성공 증가는 구별되지 않음(p = 0.294). 남은 실패 1건은 통합 확인이 인수 검사보다 약해서 통과한 경우(`김민수` 하나만 봄. #144로 고침). H5'는 승격 발생은 확인됨(E3의 0회는 설계가 아니라 계기 부족). 효과는 나빠 싼 모델 시작이 이 과제들에서는 싸지도 않고 성공도 줄였음. H9 확인. ADR-059는 모델이 쓴 계약으로도 S2가 통해 `JANGSEUNG_PLAN_CONTRACTS` 기본 켬의 근거가 생겼으나 레인 셋 이상·필드 이름이 요청에 없는 과제로 한 번 더 확인한 뒤 변경함. ADR-060은 기본 끔 유지이고 쓰려면 승격 뒤 재시도 예산을 따로 주고 "실패 N번" 승격 규칙을 둬야 함.
- **한계:** 조건별 9회에 작은 과제 3개·이 저장소 예제만 확인함. E4-c와 E3 S0(437,427)의 토큰 비교는 다른 실험이라 직접 비교가 아님. 관측 모델 목록에 승격 뒤 모델이 빠져 승격은 `usageByModel`로 확인함. 수리 횟수는 사후 복원값임. 인수 검사와 같은 값을 모두 보는 확인(#144)으로 E4-a를 다시 돌리는 일, E4-c 확장, 승격 규칙 변경 뒤 E4-b 재측정은 하지 않음.
- [e4 결과 CSV](experiments/data/2026-09-29-e4-results.csv)

## 2026-09-29 E5 가볍게 확인
- **목적:** 무거운 검증을 건너뛰는 가볍게 확인([#178](https://github.com/dj258255/jangseung/pull/178))이 토큰을 줄이는지 확인함. 사전 등록 [#181](https://github.com/dj258255/jangseung/issues/181)(추적 [#42](https://github.com/dj258255/jangseung/issues/42)). H13은 light의 성공 1건당 토큰이 full보다 30% 이상 적음. H14는 성공이 구별되지 않음(차이 1건 이하). 종단 시간 감소는 설명용.
- **방법:** S0·`claude-sonnet-5`·로컬 Claude Code 구독·엮인 과제 3개 × 3회 × 조건 2개 = 18행. 커밋 [958f5fc](https://github.com/dj258255/jangseung/commit/958f5fc) 고정. full은 전체 검증, light는 `--verify light`([#182](https://github.com/dj258255/jangseung/pull/182))로 `test`·`browser_check`·`concurrency_check`·`review`를 건너뜀. 반복마다 순서를 바꿈(r1 full→light, r2 light→full, r3 full→light). 비용은 E3와 같은 공식 단가 환산.
- **결과:** 18회 모두 유효. full 9/9·토큰 합 4,236,461·모델 호출 225·성공 1건당 470,718·$0.235·303.6초. light 9/9·5,040,712·256·560,079(+19.0%)·$0.264(+12.3%)·258.9초(−14.7%). 레인 게이트 시간 합 439.7초 대 208.2초(−53%), 통합 실행 538.9초 대 196.0초(−64%), 도구 실행 404.0초 대 384.4초(−5%). 성공 Fisher 정확 검정 p = 1.0, 짝지은 9쌍 토큰 차이 Wilcoxon 부호 순위(정확, 양측) p = 0.203(9쌍 중 6쌍에서 light가 많음. 차이 −18.3만 ~ +47.2만). 같은 조건 안 편차가 컸음(orders-list full 26.8만~50.2만, 1.9배). 토큰의 92~93%가 캐시 읽기였고 호출 1회당 약 1.9만 토큰.
- **결론:** H13 기각(light가 19% 더 썼으나 짝지은 비교로는 구별되지 않음). 건너뛴 게이트 단계는 b-studio 코드가 실행하고 모델을 부르지 않아(리뷰도 규칙 검사) 줄어드는 것은 시간뿐임. H14 확인(9/9 대 9/9, p = 1.0). 이슈의 전제("추가 토큰은 검증에 들어감")는 틀렸고 추가 토큰은 에이전트 자신의 대화(서비스를 켜고 HTTP로 확인하는 호출이 커진 문맥을 다시 읽음)에서 나옴. [ADR-063](decisions.md#adr-063-가볍게-확인은-시간을-줄이는-기능이고-토큰은-줄이지-않는다)에 따라 가볍게 확인은 빠른 피드백 기능으로만 설명하고 배포는 전체 검증을 통과한 체크포인트만 허용함.
- **한계:** 이 저장소 예제·작은 과제 3개·조건별 9회에서만 확인함. 테스트가 오래 걸리는 큰 프로젝트에서 시간 절감이 더 클 수 있음(재지 않음). 같은 설정 안 편차(1.9배)가 커서 30% 차이를 가르려면 9회보다 많이 돌려야 함. full이 재시도 턴을 더 만들 가능성은 이번 표본(18회 모두 성공)에 드러나지 않음. 에이전트의 자가 확인 호출 몫은 E6에서 잼.
- [e5 결과 CSV](experiments/data/2026-09-29-e5-results.csv)
- **색인표 표기(반올림):** 종단 시간 "−15%"는 원문 −14.7%를 반올림한 표기임.

## 조사 2026-09-29 여러 에이전트 관리 도구

- **질문:** herdr 같은 다중 에이전트 관리 경험을 b-studio 안에 넣으려면 다른 도구가 무엇을 어떻게 하는지 조사함. 1차 출처(공식 문서·엔지니어링 블로그) 기준이며 1차 출처로 확인 못 한 항목은 원문에서 미확인으로 표시함.
- **핵심 결론 1:** herdr(에이전트별 pane, idle/working 상태, 텍스트 전송, 출력 읽기)에 구조적으로 가장 가까운 것은 Conductor, Sculptor(Imbue), claude-squad 세 가지임. 셋 다 git worktree 하나가 에이전트 하나인 구조임.
- **핵심 결론 2:** GitHub Copilot Agent HQ의 Mission Control과 VS Code Agent Sessions 뷰는 "개입이 필요한 에이전트만 모아 보여주는 인박스/배지"를 제품화함. Google Antigravity, GitHub/VS Code, OpenAI Codex 모두 "mission control" 개념을 밀고 있어 같은 UX로 수렴 중임.
- **핵심 결론 3:** 격리는 로컬 도구(Cursor, Conductor, Sculptor, Vibe Kanban, claude-squad, Amp)가 거의 전부 git worktree이고 클라우드 도구(Codex Cloud, Jules, Devin, OpenHands)는 VM/컨테이너임. b-studio의 세션당 Docker 샌드박스는 후자에 가깝고 로컬 worktree 경량 병렬 옵션은 없음.
- **핵심 결론 4:** 비용 가시성을 제품에 노출한 곳은 소수임. Devin은 자식 세션별 ACU 소비량, VS Code Agent Sessions는 세션별 토큰/AI 크레딧을 보여주고 Claude Code Agent Teams는 팀원별 토큰 비용이 선형으로 늘어난다고 문서에 명시함. 나머지는 구독을 그대로 쓰므로 가시성이 없음.
- **b-studio에 없는 후보 9개:** 개입 필요 세션만 모으는 인박스/배지, 실행 중 스티어링, 경량 worktree 격리, 실행 전 계획 승인 게이트(Jules), Thread Map류 파이프라인 시각화(Amp), 상위 에이전트의 재위임(Devin·Factory), 동적 작업 큐와 셀프 클레임(Agent Teams), Fleet 전체 비용 합산 표시(있는지 불확실), 여러 터미널을 한 화면에 나란히 배치하는 split-pane 뷰. 마지막 항목이 herdr를 가장 직접 대체하는 기능이라고 원문이 적음.
- **개별 수치:** Cursor Agents Window는 최대 8개 동시 실행, Jules는 요금제별 동시 태스크 15~60개를 "Usage and limits"에 노출함.
- **출처:**
  - https://antigravity.google/blog/introducing-google-antigravity
  - https://github.blog/news-insights/company-news/welcome-home-agents/
  - https://github.blog/changelog/2025-10-28-a-mission-control-to-assign-steer-and-track-copilot-coding-agent-tasks/
  - https://code.visualstudio.com/docs/agents/run/sessions/manage-sessions
  - https://code.visualstudio.com/docs/agents/overview
  - https://openai.com/index/introducing-codex/
  - https://openai.com/index/introducing-the-codex-app/
  - https://cursor.com/docs/configuration/worktrees
  - https://code.claude.com/docs/en/agent-teams
  - https://cognition.com/blog/devin-can-now-manage-devins
  - https://cognition.com/blog/devin-2
  - https://jules.google/docs/
  - https://developers.googleblog.com/en/meet-jules-tools-a-command-line-companion-for-googles-async-coding-agent/
  - https://kiro.dev/changelog/crew/0-5/
  - https://www.vibekanban.com/
  - https://continuumcode.ai/guides/what-is-conductor/
  - https://www.producthunt.com/products/conductor-aa77ddef-e6d3-4805-a179-7b2e17b6e22e
  - https://imbue.com/product/sculptor
  - https://imbue.com/blog/sculptor-announce
  - https://github.com/smtg-ai/claude-squad
  - https://github.com/stravu/crystal
  - https://ainativedev.io/news/amp-launches-thread-map-to-help-navigate-ai-coding-agent-work
  - https://sidbharath.com/blog/factory-ai-guide/
  - https://www.openhands.dev/blog/automating-massive-refactors-with-parallel-agents
- **한계:** Antigravity 샌드박스 구조, Codex app 개입 방식(공식 페이지 403, 서드파티 가이드 기준), Kiro 실시간 개입과 결과 전달, Jules의 diff/PR 형태, Factory Droid 개입 UI, OpenHands 개입·PR 여부는 1차 출처에서 확인하지 못함. Conductor·Factory는 서드파티 글 기준임. Fleet 비용 합산 대시보드의 유무는 불확실하다고 원문이 적음. Vibe Kanban은 커뮤니티 유지보수 단계임.

## 조사 2026-09-29 부하 동시성 테스트

- **질문:** 빅테크의 부하·동시성·테스트 코드 사례와 b-studio(에이전트가 만드는 앱 A, b-studio 자체 B)에 적용할 점을 조사함.
- **핵심 결론 A:** "테스트를 썼는가"가 아니라 "무엇을 잡아내는가"를 재야 함. Meta는 뮤테이션으로 걸러 결함을 잡는 테스트만 채택률 73%로 병합함. 게이트 `test` 단계(`packages/agent/src/gate.ts`)는 종료 코드 0/비0만 보며 `studio.yaml`에 동시성 검사가 없음.
- **핵심 결론 B:** `apps/studio/bench/coordination/load.test.ts`는 이름과 달리 `tsx` 모듈 로드(#51 재발 방지) 확인 유닛 테스트이며 다중 세션/SSE 부하 테스트는 없음. `docs/troubleshooting.md` #36(공유 Gradle 캐시 잠금 충돌, 수동으로 발견, 고치는 데 시도 4번)에 실제 동시성 버그가 기록돼 있으나 자동 회귀 테스트는 없음. `session-store.ts`는 temp-write+rename 원자 쓰기만 있고 read-modify-write의 lost-update는 검증된 적 없음(우선순위 중간).
- **사례 수치:** Meta TestGen-LLM은 대상 클래스의 11.5% 개선, 추천 73% 채택. Meta ACH는 Kotlin 클래스 10,795개, 뮤턴트 9,095개, 프라이버시 강화 테스트 571개, 동등 뮤턴트 판별 정밀도 0.79/재현율 0.47(전처리 후 0.95/0.96). Google은 20억 라인, 일일 테스트 실행 1.5억+ 건, 개발자 24,000명·프로젝트 1,000+에 증분 뮤테이션 적용. FoundationDB는 누적 약 1조 CPU-시간 추정. Jepsen 2025년 Capela 테스트에서 문제 22건(크래시 14건, 안전성 위반 3건 포함). SWE-bench는 숨긴 테스트를 에이전트가 못 보는 별도 환경에서 채점하는 것이 원칙이 됨.
- **그 밖의 사례:** TigerBeetle VOPR, Antithesis(etcd 채택), Microsoft Coyote, Go race detector·jcstress·Loom·AWS Shuttle, AWS TLA+(2011년부터), Google SRE 부하 테스트, k6·Locust·Gatling, Shopify 게임데이(Genghis, Toxiproxy), Lighthouse CI. 정량 수치는 대부분 정성 서술이거나 미확인임.
- **제안(A):** 게이트에 뮤테이션 재실행 체크(1~2곳 변형), `studio.yaml`에 `concurrency_check`(동일 요청 5~10개 동시, `exactly-one-success` 등), `packages/agent/src/prompts.ts`에 실패/경계 케이스 최소 1개 기준, `browser_check`에 로드 시간 같은 단순 임계값(선택).
- **제안(B):** 실제 부하 스모크(세션 5~10개 동시 생성 + SSE, 샌드박스는 스텁), troubleshooting #36 회귀 테스트(`apps/studio/e2e/`), `session-store.test.ts`·`task-plans.test.ts`에 동시 쓰기 유닛 테스트, 세션 5개 동접 RSS 기준선 기록, SSE 5,000개 이벤트 절단 재연결 확인(우선순위 낮음). 각 제안에 변이(결함을 일부러 넣어 테스트가 잡는지) 확인 방법이 붙어 있음.
- **출처:**
  - https://arxiv.org/abs/2402.09171
  - https://engineering.fb.com/2025/02/05/security/revolutionizing-software-testing-llm-powered-bug-catchers-meta-ach/
  - https://dl.acm.org/doi/10.1145/3696630.3728544
  - https://engineering.fb.com/2025/09/30/security/llms-are-the-key-to-mutation-testing-and-better-compliance/
  - https://research.google/pubs/practical-mutation-testing-at-scale-a-view-from-google/
  - https://arxiv.org/pdf/2102.11378
  - https://testing.googleblog.com/2016/05/flaky-tests-at-google-and-how-we.html
  - https://testing.googleblog.com/2017/04/where-do-our-flaky-tests-come-from.html
  - https://arxiv.org/html/2505.23419v2
  - https://arxiv.org/pdf/2608.14711
  - https://github.blog/ai-and-ml/github-copilot/assigning-and-completing-issues-with-coding-agent-in-github-copilot/
  - https://jqwik.net/property-based-testing.html
  - https://sarajuhosova.com/assets/files/2025-pbt-in-the-wild.pdf
  - https://apple.github.io/foundationdb/testing.html
  - https://pierrezemb.fr/posts/diving-into-foundationdb-simulation/
  - https://tigerbeetle.com/blog/2026-08-20-protocol-aware-dst/
  - https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/internals/vopr.md
  - https://antithesis.com/docs/introduction/how_antithesis_works/
  - https://etcd.io/blog/2025/autonomus_testing_with_antithesis/
  - https://jepsen.io/blog
  - https://microsoft.github.io/coyote/
  - https://github.com/microsoft/coyote
  - https://go.dev/blog/race-detector
  - https://openjdk.org/projects/code-tools/jcstress/
  - https://docs.rs/loom/latest/loom/
  - https://github.com/awslabs/shuttle
  - https://lamport.azurewebsites.net/tla/formal-methods-amazon.pdf
  - https://aws.amazon.com/blogs/storage/how-automated-reasoning-helps-us-innovate-at-s3-scale/
  - https://sre.google/workbook/managing-load/
  - https://qainsights.com/jmeter-vs-k6-vs-locust-in-2026-which-load-testing-tool-should-you-pick/
  - https://shopify.engineering/four-steps-creating-effective-game-day-tests
  - https://shopify.engineering/bfcm-readiness-2025
  - https://web.dev/articles/lighthouse-ci
- **한계:** 이 문서는 조사와 제안이며 실측은 없음. Google 플레이키 테스트, Copilot 자동 테스트, AWS TLA+ 건수, 부하 도구 비교는 정량 수치 미확인임. 노트북 1인 개발 규모라 동시 쓰기 빈도가 낮다는 판단은 추정임. colima VM 6GiB 한도 때문에 세션 5개 이상 동시 기동은 troubleshooting #36에서 메모리 한계(101MB까지 하락)가 보고됨.

## 2026-09-30 E6 토큰 출처 분해
- **목적:** b-studio(S0)가 그냥 Claude Code(P0)보다 더 쓰는 토큰이 어디서 나오는지 모델 호출별로 분해함. 질문 등록 [#187](https://github.com/dj258255/jangseung/issues/187), 측정 도구 [#185](https://github.com/dj258255/jangseung/issues/185)·[#190](https://github.com/dj258255/jangseung/issues/190). 측정 실험이라 두 조건의 우열은 판정하지 않음.
- **방법:** P0와 S0 각 3회 = 6행. 커밋 [a6bd7d3](https://github.com/dj258255/jangseung/commit/a6bd7d3) 고정. 호출마다 문맥 크기·모델 출력 글자·부른 도구·결과 크기를 기록([#186](https://github.com/dj258255/jangseung/pull/186))해 문맥 합을 고정 문맥·출력 재읽기·도구 결과 재읽기·비워서 줄어든 양으로 나눔. 첫 시도는 무효(출력 토큰이 호출당 1~16으로 잡혀 `Write` 내용이 도구 결과 재읽기로 잘못 잡힘)라 [#191](https://github.com/dj258255/jangseung/pull/191)로 고치고 6회를 처음부터 다시 돌림.
- **결과:** P0 3/3·토큰 합 602,018·호출 26·세션 첫 호출 문맥 평균 13,504·$0.488. S0 3/3·1,699,096(2.8배)·호출 88(3.4배)·첫 호출 문맥 **2,289**·$0.825. 문맥 합은 P0 574,402(고정 351,214 61.1%·출력 재읽기 46,406 8.1%·도구 결과 176,782 30.8%), S0 1,667,160(고정 375,074 22.5%·출력 267,646 16.1%·도구 결과 1,024,440 61.4%). S0 − P0 차이 1,092,758 중 도구 결과 재읽기 +847,658(78%)·출력 재읽기 +221,240(20%)·고정 문맥 +23,860(2%). S0 도구별 재읽기는 `run_in_service` 544,722(32.7%, 30회·결과 80,705자)·`read_file` 257,719(15.5%)·`list_files` 135,686(8.1%)·`service_logs` 40,426(2.4%)·`http_request` 20,378(1.2%). P0는 `Read`가 27.1%로 가장 컸음.
- **결론:** 고정 문맥은 b-studio가 Claude Code 기본 시스템 프롬프트 대신 자체 프롬프트 4,448자와 도구 11개(설명 4,397자)만 실어 P0의 1/6임. 도구 설명 줄이기는 이 과제에서 효과가 거의 없음. 추가 토큰의 대부분은 도구 결과 재읽기이고 가장 큰 것은 게이트와 겹치는 `run_in_service` 확인임. 줄일 대상은 호출 수와 도구 결과이며 [#192](https://github.com/dj258255/jangseung/issues/192)로 자가 확인 lean 모드(`JANGSEUNG_SELF_CHECK=lean`, 기본 끔)를 만들고 효과는 E7([#193](https://github.com/dj258255/jangseung/issues/193))에서 잼.
- **한계:** 조건마다 1회(과제별 1회씩)라 우열 판정 없음. 원인 해석(프롬프트가 "끝내기 전에 확인하라"와 "게이트가 직접 돌린다"를 함께 말함)은 도구 이름과 호출 수에서 나온 것이며 `run_in_service`로 무엇을 돌렸는지(명령)는 기록에 없어 확인하지 못함. 구독 모드에서는 오래된 도구 결과 비우기가 동작하지 않고 Claude Code 자체 압축도 켜지지 않음(비워서 줄어든 양 0). 과제가 크면 도구 결과 몫이 더 커질 것이라는 말은 추정임. 이 저장소 예제·작은 과제 3개에서만 확인함.
- [e6 결과 CSV](experiments/data/2026-09-30-e6-results.csv)
- **다른 문서가 인용하는 값:** S0 문맥 합의 61%(원문 표 61.4%)가 도구 결과를 다시 읽은 양임(원문 "Q2 도구 결과" 문장).

## 2026-09-30 E7 자가 확인 lean
- **목적:** 게이트와 겹치는 자가 확인을 줄이는 lean 모드([#192](https://github.com/dj258255/jangseung/issues/192), [#194](https://github.com/dj258255/jangseung/pull/194))가 성공을 유지하면서 토큰을 줄이는지 확인함. 사전 등록 [#193](https://github.com/dj258255/jangseung/issues/193), 근거는 E6. lean은 프롬프트가 겹치는 확인을 하지 말라고 안내하고 성공한 명령 출력을 800자만 돌려줌(실패는 그대로). H15는 lean의 성공 1건당 토큰이 full보다 25% 이상 적음. H16은 성공이 구별되지 않음(차이 1건 이하).
- **방법:** S0·`claude-sonnet-5`·로컬 Claude Code 구독·엮인 과제 3개 × 3회 × 조건 2개 = 18행. 커밋 [e9d8744](https://github.com/dj258255/jangseung/commit/e9d8744) 고정. `--self-check full` 대 `--self-check lean`. 반복마다 순서를 바꿈(r1 full→lean, r2 lean→full, r3 full→lean). 비용은 E3와 같은 공식 단가 환산.
- **결과:** 18회 모두 유효. full 9/9·토큰 합 3,826,056·호출 215·성공 1건당 425,117·$0.211·272.4초. lean 9/9·2,243,749·181·**249,305(−41.4%)**·$0.146(−30.9%)·260.8초(−4.3%). 참고로 E6 P0는 200,673. 성공 Fisher 정확 검정 p = 1.0, 짝지은 9쌍 Wilcoxon 부호 순위(정확, 양측) p = 0.164(5쌍에서 lean이 적음). 과제별 3회 평균은 order-detail 727,955 대 277,183(−62%), orders-list 344,389 대 222,723(−35%), order-summary 203,007 대 248,010(+22%). 도구 결과 재읽기 2,117,880 대 922,087(−56%). `run_in_service` 호출 71 대 83·결과 글자 169,196 대 52,075·재읽기 1,065,257 대 239,810(−77%). `http_request` 19 대 0·`service_logs` 6 대 0·`restart_service` 26 대 16. 게이트 실패 서명은 두 조건 모두 0건. 레인 게이트 시간 합은 351초에서 578초로 늘었음.
- **결론:** H15는 추정치가 기준을 넘었으나 통계로는 확인되지 않음(p = 0.164. order-summary는 반대 방향). H16 확인(9/9 대 9/9, p = 1.0). 줄인 것은 대부분 성공한 명령 출력 줄이기이고 프롬프트 안내는 끝난 변경을 확인하는 호출을 없앴지만 명령 실행 자체는 줄이지 못함. 두 변경을 한 설정으로 묶어 몫은 따로 판정하지 못함. [ADR-064](decisions.md)로 기본 자가 확인 범위를 lean으로 바꿈(`JANGSEUNG_SELF_CHECK=full`이면 이전 동작). 벤치 기본은 E1~E7과 같은 조건 비교를 위해 full 유지.
- **한계:** 같은 설정 안 편차가 커서 9회로는 이 크기의 차이도 확정하기 어려움. E6 P0와의 비교는 다른 날의 다른 실험이라 직접 비교가 아님. 이 저장소 예제·작은 과제 3개·조건별 9회에서만 확인함. 계속 볼 것은 게이트 시간 증가의 대가(레인 게이트 합 +64%)와 과제가 커져 에이전트의 자가 확인이 실패를 먼저 잡던 경우가 사라지는지임. 그냥 Claude Code가 실패할 만한 더 어려운 과제에서 b-studio 검증이 성공을 늘리는지는 재지 않음. 출력 줄이기만 켠 조건과 프롬프트 안내만 켠 조건은 따로 재지 않음.
- [e7 결과 CSV](experiments/data/2026-09-30-e7-results.csv)
- **색인표 표기(반올림):** "24.9만"은 lean 성공 1건당 249,305, "−41%"는 −41.4%, "20.1만"은 E6 P0 200,673을 반올림한 표기임.

## 2026-09-30 E8 계획 실행 분리
- **목적:** 큰 모델(Opus)이 도구 없이 계획을 한 번 쓰고 작은 모델(Haiku)이 실행하는 구조(ADR-075)가 비용을 줄이는지 확인함. 사전 등록 [#238](https://github.com/dj258255/jangseung/issues/238), 기능 [#237](https://github.com/dj258255/jangseung/pull/237)·[#242](https://github.com/dj258255/jangseung/pull/242). H17은 split의 성공 1건당 환산 비용이 Sonnet 단독보다 30% 이상 적음. H18은 split 성공이 Sonnet 단독과 구별되지 않음(차이 1건 이하). H19는 split이 Haiku 단독보다 성공이 많거나 같다면 성공 1건당 비용이 적음.
- **방법:** 엮인 과제 3개 × 조건 3개(sonnet `--model sonnet`, split `--plan-model opus --execute-model haiku --plan-always`, haiku `--model haiku`) × 3회 = 27행. 로컬 Claude Code 구독. 9묶음 중 8묶음은 [6886617](https://github.com/dj258255/jangseung/commit/6886617) Sonnet 1회차 한 묶음만 [e6b77c1](https://github.com/dj258255/jangseung/commit/e6b77c1)에서 실행함(차이는 Sonnet 조건 실행 경로를 바꾸지 않음). 자가 확인은 full. 사전 등록과 다른 점은 `opus` 별칭이 실제로 `claude-opus-5`로 풀려 Opus 5 단가($5/$25·캐시 읽기 $0.50·5분 캐시 쓰기 $6.25)를 쓴 것임. 나머지 단가는 Sonnet 5 $2/$10/$0.20/$2.50, Haiku 4.5 $1/$5/$0.10/$1.25.
- **결과:** 27회 모두 유효. sonnet 9/9·토큰 합 4,200,085·성공 1건당 466,676·**$0.233**·6.2분. haiku 7/9·6,078,524·868,361·$0.224·7.3분. split 5/9·16,580,830·3,316,166·**$1.488(+538%)**·15.2분. split 합계 $7.44는 계획 호출 $2.63(토큰 14만)·Opus 승급 실행 1건 $1.75·나머지 Haiku 실행임. 성공 Fisher 정확 검정 split 대 sonnet p = 0.082, split 대 haiku p = 0.62. 짝지은 9쌍 비용 Wilcoxon 부호 순위(정확, 양측) split 대 sonnet·split 대 haiku 모두 p = **0.008**(split이 싼 쌍 1/9). 실행 기록 평균은 sonnet 대 haiku 대 split 순으로 파일 쓰기 4.4·3.7·11.2, 파일 고치기 0.1·1.2·5.4, 턴 25.7·31.6·58.4, 최대 문맥 29,549·31,086·62,268. 실패 6건은 haiku 2건(게이트를 통과한 뒤 "Loading..." 화면으로 인수 확인 실패)과 split 4건(레인 게이트 2건·`/orders/1` 404·상대 주소 fetch "Failed to parse URL").
- **결론:** H17 기각(538% 많음). H18 기각(5/9 대 9/9, 4건 차이). H19 기각(split은 haiku보다 성공이 적고 성공 1건당 비용 6.7배). 계획을 받은 Haiku는 단독보다 파일 쓰기 3배·고치기 4.5배·턴 1.8배·최대 문맥 2배였고 둘이 함께 두 배가 되어 토큰이 약 4배. 등록 밖 설명으로 haiku 대 sonnet은 성공 1건당 비용이 거의 같음(−4%)이고 성공 7/9 대 9/9(p = 0.47). [ADR-075](decisions.md)는 기본 끔 유지이고 짧은 요청을 `simple`로 분류해 건너뛰는 기본 `auto`가 맞았다는 근거임. 계획 프롬프트는 재측정 전에 먼저 최소 변경으로 좁히고 길이를 요청 크기에 맞추며 벤치는 계획 텍스트를 결과에 남기도록 고침.
- **한계:** 계획 원문은 벤치가 세션 폴더를 지워 남지 않아 "계획이 과제보다 큰 설계를 적었다"는 설명은 도구 호출 수에서 추론한 것임. split r3 order-summary 실패는 CLI 쪽 비정상 종료(`ede_diagnostic`)일 수 있으나 사전 등록대로 실패로 셌고 이 건을 빼도 split은 5/8이며 비용 결론은 같음. 이 저장소 예제·작은 과제 3개·조건별 9회에서만 확인함. 크고 모호한 과제에서 계획이 값을 하는지는 답하지 못함. Haiku가 통과한 로딩 상태 화면을 게이트가 잡게 보강할지는 보지 않음.
- [e8 결과 CSV](experiments/data/2026-09-30-e8-results.csv)
- **다른 문서가 인용하는 값:** 계획 호출만의 비용이 Sonnet이 과제 9개를 모두 한 비용 $2.10보다 컸음(원문). Haiku 실패 한 건은 `/dashboard`에 합계 45,000이 없고 "Loading..."으로 끝남. **색인표 표기(반올림):** 성공 1건당 $0.23은 $0.233, $0.22는 $0.224, $1.49는 split 1.488을 반올림한 표기임.

## 조사 2026-09-30 PR 중심 에이전트 흐름

- **질문:** "첫 1~2번 리뷰 라운드는 자동화할 수 있고 사람의 판단은 머지 결정에 몰린다", "오래된 브랜치는 싼 에이전트가 다시 맞춘다", "반복 행동은 스크립트로 굳힌다", "뼈대는 비싼 모델·지루한 부분은 싼 모델" 같은 실무자 주장을 큰 팀이 실제로 어떻게 하는지 조사함. 검토 문서이며 무엇을 만들지는 ADR로 남김.
- **핵심 결론 1(리뷰 라운드):** 공통점은 라운드 수에 상한을 두고 머지 판단은 사람이 하는 것임. Stripe Minions는 CI 피드백 두 라운드 뒤 사람에게 돌려보내고 주당 1,300건 넘는 PR이 머지됨(원문 확인). Uber uReview는 주당 약 6.5만 건 diff의 90% 넘게 분석하고 코멘트 75%가 유용 표시, 65% 넘게 반영(사람 코멘트 51%), 연 39 개발자년 절감 추산(원문 확인). Cursor Bugbot은 자동 수정 PR당 최대 3회임.
- **핵심 결론 2(충돌):** Graphite `gt sync`는 충돌을 LLM으로 풀지 않고 사람에게 넘김. GitHub "Fix with Copilot"와 GitLab Duo는 성공률을 공개하지 않음. Google LSC/Rosie는 원자적 조각으로 나눠 자동 승인함.
- **핵심 결론 3(스크립트화):** Anthropic Agent Skills는 정렬을 토큰으로 생성하는 것이 알고리즘 실행보다 훨씬 비싸다는 논지임. 코드 실행 + MCP는 도구 정의 15만 토큰이 2천 토큰(98.7% 절감)임.
- **핵심 결론 4(모델 나누기, 원문 확인):** Cognition Devin Fusion은 FrontierCode 1.1에서 63.1점을 과제당 $1.35에 냄. Opus 5는 63.6점 $3.51, Fable 5는 64.9점 $10.53이며 Fable 5와 조합하면 같은 성능에 41% 저렴하고 머지된 PR의 88%를 자동 라우터가 처리함. Anthropic 멀티에이전트 조사 시스템은 채팅 대비 토큰 약 4배, 멀티에이전트 약 15배임. 16개 병렬 Claude C 컴파일러는 세션 약 2,000개에 $20,000이며 검증기가 거의 완벽해야 한다는 교훈임.
- **핵심 결론 5(문맥 감시):** OpenHands Condenser는 압축하지 않으면 비용이 제곱, 압축하면 선형이며 API 비용 50% 절감을 보고함. Aider는 수동 `/tokens`, `/drop`만 둠.
- **b-studio 대비:** 이슈에서 PR, 검증 게이트, PR 미리보기, 계획 이슈 발행, 토큰 보고서는 있음. 문맥 급증 원인 표시는 토큰 탭으로 이번에 추가함. PR 자동 리뷰 1~2라운드, 머지 전 자동 rebase, 반복 행동의 스크립트 제안, 세션 포크는 없음. 계획은 비싼 모델·실행은 싼 모델 라우팅은 절반(싼 모델에서 비싼 모델로 올리는 승급만 있고 꺼져 있음)임.
- **추천 순서:** 문맥 급증 원인 표시(S), PR 자동 리뷰 1~2라운드와 라운드 상한(M), 계획·실행 모델 나누기(S~M, E 실험으로 성공률과 토큰 측정), 반복 행동 스크립트 제안(M), 머지 전 자동 rebase(M), 수십 세션 중간 오케스트레이터(L).
- **다른 문서가 인용하는 값(원문):** 쓰지 않는 스크립트는 문맥에 0토큰이라는 Anthropic 글의 논지가 있음.
- **출처:**
  - https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2
  - https://www.uber.com/en-IT/blog/ureview/
  - https://cursor.com/docs/bugbot
  - https://claude.com/customers/graphite
  - https://devblogs.microsoft.com/dotnet/ten-months-with-cca-in-dotnet-runtime
  - https://research.google/blog/resolving-code-review-comments-with-ml
  - https://graphite.com/docs/collaborate-on-a-stack
  - https://abseil.io/resources/swe-book/html/ch22.html
  - https://www.anthropic.com/engineering/equipping-agents-for-the-real-world-with-agent-skills
  - https://www.anthropic.com/engineering/code-execution-with-mcp
  - https://developers.openai.com/codex/record-and-replay
  - https://www.cognition.com/blog/devin-fusion
  - https://aider.chat/2024/09/26/architect.html
  - https://www.anthropic.com/engineering/multi-agent-research-system
  - https://www.anthropic.com/engineering/building-c-compiler
  - https://code.claude.com/docs/en/sessions
  - https://code.claude.com/docs/en/costs
- **한계:** 원문 확인 출처는 Stripe Minions, Uber uReview, Devin Fusion뿐임. 나머지는 조사 에이전트가 읽은 요약만 확인했으므로 인용 전에 원문과 대조해야 함(Graphite 67%·90초, Copilot .NET 머지율 38.1%에서 69%, Google 코멘트 52%·적용률 70% 넘음 포함). 충돌 자동 해결의 성공률은 공개된 값이 없음.

## 조사 2026-09-30 에이전트 토큰 줄이기

- **질문:** E3~E5 실측(작은 엮인 과제에서 b-studio S0는 성공 1건당 토큰이 P0의 약 2배인 43.7만 대 21.8만, 토큰의 92~93%가 캐시 읽기, 호출당 약 1.9만, 게이트는 모델을 부르지 않아 건너뛰어도 토큰이 줄지 않음(E5), 도구 결과 예산은 캐시 읽기 34% 감소(E3))을 근거로 "호출마다 다시 읽히는 것"을 다른 팀이 어떻게 줄이는지 조사함. 추적 #42, 결정은 실측(E6, #187) 뒤 ADR로 남김.
- **b-studio에서 새로 안 사실:** 구독 모드(로컬 Claude Code 러너)에서는 오래된 도구 결과 비우기(`packages/agent/src/context-clearing.ts`, 문맥 6만 토큰에서 발동, 최근 4개 유지)가 동작하지 않음. 직접 API 루프(`loop.ts`)에만 있고 E5 18회에서 비운 횟수는 0임. 구독 모드에서 줄일 수 있는 것은 도구 결과 크기, 고정 문맥(시스템 프롬프트·도구 설명), 호출 수 셋임.
- **고정 문맥(Tool Search·Programmatic Tool Calling은 원문 확인):** Anthropic Tool Search Tool은 토큰 85% 감소, 정확도 Opus 4 49%에서 74%, Opus 4.5 79.5%에서 88.1%. Programmatic Tool Calling은 43,588에서 27,297 토큰(37% 감소). Code execution with MCP는 150,000에서 2,000 토큰(98.7%, 요약만 확인).
- **도구 결과(context editing 수치는 원문 확인, 나머지는 코드에서 읽은 값):** Anthropic context editing은 100턴 웹 검색 평가에서 토큰 84% 감소, 성능은 단독 29%·메모리 도구와 함께 39% 향상. 코드에서 읽은 값으로 gemini-cli는 최근 3턴(`RECENT_TURNS_PROTECTED = 3`)만 원문 유지·그 이전은 2KB 미리보기·저장 시 64KB 자르기, OpenCode는 최근 4만 토큰 보호·2만 토큰 넘게 쌓이면 지움(`PRUNE_PROTECT`·`PRUNE_MINIMUM`), Codex는 가운데를 자르고 앞뒤를 남김. SWE-agent는 최근 n개 관측만 남기는 방식이 프롬프트 캐싱을 깬다고 주석에 적음.
- **공통점:** 앞쪽 기록을 고치면 그 지점부터 캐시가 깨짐. 정해진 때에만 드물게 지우거나 압축을 "새 대화 시작"으로 보는 두 방식으로 나뉨. 결과를 처음부터 작게 돌려주면 캐시를 깨지 않으며 구독 모드에서 쓸 수 있는 유일한 방식임.
- **지식 공유(Anthropic 멀티에이전트 글의 수치는 원문 확인):** Anthropic 멀티에이전트 글에서 에이전트 30개 중 18개가 같은 브랜치 이름(`mvp-game-loop`)을 만듦. 숨은 정보 과제는 최신 모델 그룹 약 85%, 다른 모델 17~36%임. 협력 무리는 취약점 266개(2,700만 토큰), 독립 병렬은 21개(650만 토큰)이며 토큰도 4배 씀. b-studio E2에서 계약만 먼저 공유한 S2가 계약 공유 17/18 대 공유 없음 9/18로 가장 좋았고 게시판 공유는 더 낫지 않았음. 검증된 계약과 실패만 공유하고 검증 안 된 성공은 퍼뜨리지 않는 방향임.
- **모델 전환(Devin Fusion 수치는 원문 확인):** Cognition Devin Fusion은 압축 때 모델을 바꿔 FrontierCode에서 최대 60% 비용 개선(회사 자체 벤치마크), 병합 PR 88%를 자동 라우터가 처리함. E4의 "Haiku로 시작해 실패하면 Sonnet으로 올리기"는 1/9로 나빴으나 위 방식은 단계 경계에서 전환하는 반대 방향이라 E4로 판단할 수 없고 따로 재야 함. 에이전트 자가 확인을 줄이면 토큰이 준다는 정량 근거는 찾지 못함.
- **적용 후보(E6 실측으로 순서 확정):** A 큰 도구 결과를 작업 공간 파일로 빼고 앞뒤 요약+경로만 반환, B 고정 문맥 줄이기, C 게이트와 겹치는 자가 확인 줄이기(근거 약함), D 단계 경계에서 싼 모델로 전환(성공률 실험 별도), E 검증된 계약과 실패만 공유(성공률 실험 별도).
- **출처:**
  - https://www.anthropic.com/engineering/advanced-tool-use
  - https://www.anthropic.com/engineering/code-execution-with-mcp
  - https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents
  - https://claude.com/blog/context-management
  - https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus
  - https://github.com/google-gemini/gemini-cli/blob/fe6350238c18/packages/core/src/context/chatCompressionService.ts
  - https://github.com/sst/opencode/blob/7945de208964/packages/opencode/src/session/compaction.ts
  - https://github.com/openai/codex/blob/d515b2f85ec1/codex-rs/utils/output-truncation/src/lib.rs
  - https://github.com/SWE-agent/SWE-agent/blob/3ea751c087f3/sweagent/agent/history_processors.py
  - https://www.langchain.com/blog/context-engineering-for-agents
  - https://www.anthropic.com/research/multiagent-systems
  - https://cognition.com/blog/dont-build-multi-agents
  - https://cognition.com/blog/multi-agents-working
  - https://cognition.com/blog/devin-fusion
  - https://github.com/Aider-AI/aider/blob/5dc9490bb35f/aider/coders/architect_coder.py
  - https://www.anthropic.com/engineering/built-multi-agent-research-system
- **한계:** 원문을 직접 열어 대조한 것은 Advanced tool use, context management, multiagent-systems, Devin Fusion뿐이고 나머지는 요약만 확인함. FrugalGPT(최대 98%)·RouteLLM(85% 이상) 라우팅 수치는 질문·답 벤치마크 값이라 코딩 에이전트에 옮길 수 없고 공식 블로그가 직접 인용한 곳도 확인 못 함. 공유가 무조건 좋지는 않음(Cognition 리뷰 에이전트는 공유 없을 때 더 잘 찾음). Claude Code 기본 시스템 프롬프트와 b-studio 자체 프롬프트 중 어느 쪽 고정 문맥이 큰지는 E6에서 재야 함.

## 2026-10-01 E9 좁힌 계획의 분리 실행

- **목적:** Opus 계획 + Haiku 실행(split)의 계획 프롬프트를 "요청이 요구하는 최소 변경"으로 좁히면 과잉 구현이 막히고 비용이 내려가는지 확인함. 가설 H20(성공 1건당 비용이 E8-split $1.49의 절반 이하)·H21(평균 턴 41 이하)·H22(E8-sonnet $0.23보다 30% 이상 저렴)를 이슈 #248에 사전 등록함.
- **방법:** 커밋 e3449bc(#247 머지) 고정 작업 트리. S0, `--plan-model opus --execute-model haiku --plan-always`, 과제 3개(orders-list·order-detail·order-summary) × 3회 = 9회. 로컬 Claude Code 구독, 자가 확인 full, 단가는 E8과 같음. 비교 기준은 E8의 sonnet·haiku·split 결과를 그대로 사용함.
- **결과:** E9-split 9/9 성공, 성공 1건당 $0.295(E8-split 5/9 · $1.488, E8-sonnet 9/9 · $0.233, E8-haiku 7/9 · $0.224). 비용 $2.66 중 계획 호출이 $1.14(43%)이고 계획 원문 27건 평균 1,126자, 승급 0회. 평균 턴 31.2(E8-sonnet 25.7 · E8-haiku 31.6 · E8-split 58.4), 파일 쓰기 2.1(E8-split 11.2). 짝지은 비용 E9-split − E8-split Wilcoxon p = 0.027(9쌍 중 8쌍에서 쌈), E9-split − E8-sonnet p = 0.055. 성공 비교는 E9-split 9/9 대 E8-split 5/9 Fisher p = 0.082, 대 E8-haiku 7/9 p = 0.47. Haiku 단독이 1/3이던 order-summary를 E9-split은 3/3 성공함.
- **결론:** H20 확인(−80%)·H21 확인. H22 기각(Sonnet 단독보다 27% 비쌈, 계획을 뺀 실행 비용은 과제당 $0.169로 Sonnet보다 쌈). ADR-075의 기본 끔을 유지하고 좁힌 프롬프트는 그대로 둠. 계획-실행 분리는 계획 고정비가 실행 절약분보다 작은 큰 과제에서 값을 할 것으로 보고 다음에 잼.
- **한계:** 예제(Spring Boot api와 Next.js web), 작은 과제 3개, 조건별 9회에서만 확인함. 짝지은 비교는 다른 날 다른 시각의 실행이고 E9-split의 성공 우위는 p = 0.47로 확정이 아님. 큰 과제와 Sonnet 계획 + Haiku 실행 조합은 재지 않음.
- 관련 이슈 [#248](https://github.com/dj258255/jangseung/issues/248), 변경 [#247](https://github.com/dj258255/jangseung/pull/247), 선행 실험 E8(계획 실행 분리). 데이터 [2026-10-01-e9-results.csv](experiments/data/2026-10-01-e9-results.csv)
- **색인표 표기(반올림):** 성공 1건당 "$0.30"은 원문 표의 $0.301을 반올림한 표기임.

## 2026-10-05 E11 게시판 topology

- **목적:** S3 게시판에서 레인 간 직접 읽기를 끊은 star가 mesh보다 성공을 잃는지, 통신을 얼마나 줄이는지 확인함. H26(star 성공이 mesh보다 3건 이상 적음)·H27(star 게시·읽기 바이트 중앙값이 mesh의 50% 이하)·H28(성공 1건당 토큰이 ±15% 안)을 이슈 #392에 사전 등록함.
- **방법:** 실행 시점 main `65c59a0`. S3, `--topology mesh` 대 `--topology star`, 엮인 과제 3개 × 3회 = 조건당 9회, 로컬 Claude Code sonnet, 고정 계획(presetPlan), 자가 확인 lean, 반복마다 mesh와 star 교대 직렬, `--force`. 레인 2개·그룹 없음이라 hierarchical은 star와 같아져 제외함.
- **결과:** 성공 mesh 7/9 대 star 5/9, Fisher 양측 p = 0.620(mesh만 성공 2쌍, star만 0쌍, 동률 7쌍). 총 토큰 3,267,834 대 3,608,233(+10.4%), 성공 1건당 토큰 466,833 대 721,647(+55%). 게시·읽기 중앙값 2/2 대 2/3, 읽기 바이트 0인 행 5/9 대 4/9, 종단 중앙값 276초 대 268초. 실패 6건 중 5건은 web 화면 500, 1건은 배송 메모 문구 누락으로 모두 레인 경계 불일치 계열.
- **결론:** H26 기각. H27은 판정 불가(mesh 읽기 바이트 중앙값이 0이라 비교할 통신량이 거의 없었음). H28은 등록 기준으로 기각이나 총 토큰은 +10.4%이고 차이는 성공 분모(7 대 5)에서 옴. topology는 활성 성분이 아니고 활성 성분은 읽는 시점임(계약이 게시되기 전에 읽으면 mesh도 star와 같음). mesh에서 읽기 0바이트인데 성공한 행이 3건 있음. 기본 권장은 S2(ADR-059) 유지, S3를 쓸 거면 읽기 타이밍 보장이 먼저(후속 이슈 [#393](https://github.com/dj258255/jangseung/issues/393)).
- **한계:** 레인 2개·과제 3개 × 3회라 topology 효과의 규모 주장이나 에이전트가 많은 밀집 통신 구조로의 일반화는 못 함. 성공 1건당 토큰은 분모에 민감해 2건 차이가 +55%를 만듦. 1차 배치 18회는 colima VM의 DNS 단절로 샌드박스 빌드에서 전부 실패해 2차 배치로 측정함. 다른 프로젝트 컨테이너 39개(약 8.6GiB)가 상주한 채 `--force`로 돌려 종단 시간에 소음이 있을 수 있음. 비용은 구독 CLI라 토큰으로만 적음.
- 관련 이슈 [#392](https://github.com/dj258255/jangseung/issues/392), ADR-059

## 2026-10-07 E10 자동 모델 선택

- **목적:** claude-code의 요청별 자동 모델 선택(auto, ADR-091)이 Sonnet 고정보다 싼지 확인함. H23(성공 1건당 비용이 Sonnet 고정의 120% 이내)·H24(성공 건수 차이 1건 이하)·H25(과제당 모델 전환 평균 1회 미만)를 이슈 #411에 사전 등록함.
- **방법:** 커밋 057b3ee(#419 병합 직후) 고정 워크트리. S0, `--backend claude-code --model auto` 대 `--model sonnet`, 과제 3개 × 3회, 바퀴마다 auto → sonnet 교대, 자가 확인 full. 2026-10-06 19:38 ~ 23:13 KST의 2차 실행이고 1차 실행은 네트워크 장애로 18회 중 14회가 environment 실패라 무효 처리함. 단가는 E8과 같음.
- **결과:** auto 8/9 · 성공 1건당 $0.446(토큰 합 4,583,928, 종단 중앙값 6.3분), sonnet 7/9 · $0.234(토큰 합 3,010,079, 5.0분). 성공 비교 Fisher 양측 p = 1.0. 비용 차이는 order-summary에서 나옴(auto $0.740 · Opus 3번 모두, sonnet $0.193). 요청의 샘플 상태 이름 "결제 완료(PAID)"의 "결제"가 `HIGH_RISK` 정규식에 걸려 Opus로 올라감. 모델 전환과 승격(`model_escalated`)은 0회. 실패 3건은 lane_gate 2건(auto r3 orders-list, sonnet r2 order-detail)과 environment 1건(sonnet r2 order-summary).
- **결론:** H23 기각(비율 1.91, 기준 1.20 이하), H24 채택, H25 채택. stickiness 자체는 문제를 만들지 않았으나 위험 키워드가 "어떤 단어가 있는가"를 봄. claude-code 기본 모델은 Sonnet 고정을 유지하고 auto는 사람이 고르는 선택지로만 남김. 위험도 분류를 바꾸기 전에는 결제 도메인에서 auto를 권하지 않음.
- **한계:** order-summary를 뺀 비교(auto $0.27 대 Sonnet $0.25, 비율 108%)는 사전 등록하지 않은 탐색 비교임. lane_gate 2건은 같은 시간대(21:00 무렵)에 모델 호출이 거의 없이 시간 초과가 났고 네트워크 장애로 보이나 근거가 없어 확정하지 못함. 키워드 개선 뒤 재측정과 lane_gate 시간 초과 원인 기록은 하지 않음.
- 관련 [#411](https://github.com/dj258255/jangseung/issues/411), [#419](https://github.com/dj258255/jangseung/pull/419), [ADR-091](decisions.md#adr-091-cli-백엔드-자동-모델-선택), [ADR-047](decisions.md#adr-047-멀티-모델-라우터-공통-도구-계약-위에서-검증된-작업당-비용을-고른다). 데이터 [2026-10-07-e10-results.csv](experiments/data/2026-10-07-e10-results.csv)
- **색인표 표기:** "+91%"는 원문 "Sonnet 고정($0.234)의 191%"를 증가율로 바꿔 쓴 표기임.

## 2026-10-07 E12 혼합 런타임 게시판

- **목적:** 레인마다 다른 CLI(api Claude Code + web Command Code, ADR-117)를 붙여도 S3 게시판으로 협업하는지, Claude 구독 사용량이 얼마나 줄어드는지 확인함. H29(혼합 성공이 Claude 단독과 1건 이하 차이)·H30(web 레인이 게시판을 쓴 실행 7/9 이상)·H31(Claude 토큰 합 30% 이상 감소)·H27 재검(#396 뒤 빈 게시판을 읽은 레인 비율이 E11보다 낮음)을 이슈 #428에 사전 등록함.
- **방법:** 커밋 ba1a79c(#427 병합 직후)에서 2026-10-07 05:04 ~ 07:09 KST. S3 `--topology mesh`, `--backend claude-code --model sonnet`. mixed는 `--lane-backend api=claude-code --lane-backend web=commandcode`(모델 지정 없음), claude는 모든 레인 Claude Code. 3과제 × 3바퀴 교대, 자가 확인 full. 재측정 E12b는 2026-10-07 22:38 ~ 10-08 00:25에 커밋 8d678a2(#449 게시판 배선·사용량 집계, #455 중단 처리 뒤)에서 mixed만 9회.
- **결과:** 1차 mixed 4/9(Claude 토큰 916,113, web 레인 게시판 사용 0/9, 종단 중앙값 8.3분) 대 claude 9/9(3,015,259, 9/9, 4.5분), Fisher p = 0.029. 혼합 실패 5건은 acceptance 4건과 lane_gate 1건. 빈 게시판을 읽은 레인 E11 mesh 14/18 → E12-claude 0/17, 읽기 바이트 중앙값 10 → 466, 성공 7/9 → 9/9. E12b mixed 9/9, web 게시판 사용 9/9(실행당 3~8회), Claude 토큰 702,436(단독 대비 0.23), Command Code 토큰 18,176,948, 종단 중앙값 11.1분.
- **결론:** 1차의 4/9 원인은 모델이 아니라 배선이었음(`commandcode-runner.ts`가 `buildTools(project)`를 게시판 옵션 없이 호출, OpenCode·Gemini 실행기도 같음). 1차에서 H29·H30 기각, H31 채택, H27 재검 채택. E12b에서 H29·H30·H31 모두 채택. 혼합 런타임은 모든 레인이 같은 도구 계약을 받는 전제에서만 쓰고 `backendSupportsBoard`가 시작 전에 확인함. Claude 구독 사용량을 덜어야 할 때 고르는 선택지이고 시간과 총 토큰은 늘어남.
- **한계:** 1차는 사전 등록 때 실행기가 게시판 도구를 받지 못하는 제약을 확인하지 못해 H30이 시험되지 않음. 1차에서는 Command Code 레인 사용량이 집계에서 빠져 혼합 전체 비용을 셀 수 없었음. E12b의 Command Code 1,818만 토큰은 Claude에서 아낀 231만 토큰의 약 8배이고 종단 시간은 단독의 2.5배임. 구독 한도가 다른 계정에 사용량을 나눠 싣는 효과일 뿐 같은 계정 안에서 비용을 줄이지 않음. E12b 1차 시도 두 번은 중단 신호 처리 누락(#455 수정)과 네트워크 단절로 결과를 내지 못함.
- 관련 [#428](https://github.com/dj258255/jangseung/issues/428), ADR-117. 데이터 [2026-10-07-e12-results.csv](experiments/data/2026-10-07-e12-results.csv), [2026-10-08-e12b-results.csv](experiments/data/2026-10-08-e12b-results.csv)
- **색인표 표기:** "Claude 토큰 23%"는 원문 "단독 대비 0.23"을 퍼센트로 쓴 표기임.

## 2026-10-08 E13 공유 범위 비교

- **목적:** 에이전트 사이의 공유를 늘리면 엮인 과제의 깨짐이 줄어드는지 확인함. E1(격리 4/9)과 E2(경계 계약 9/9)에 이어 S6(전체 트레이스 공유, Cognition 처방)와 S7(조정자 8초마다 요약 재배포, Anthropic 패턴)을 같은 하네스에서 잼. H12-1(S6 성공 8/9 이상, 입력 토큰 S2의 2배 초과)·H12-2(S7 성공 8/9 이상, 토큰은 S2와 S6 사이, 종단 시간은 S2보다 늚)·H12-3(성공 8/9 이상 중 토큰 최소는 S2)을 이슈 #497에 사전 등록함.
- **방법:** 2026-10-08 KST 10:40 ~ 14:21, 구현 커밋 324090c, 중계 루프 견고화 bc5531f. 엮인 과제 3개(orders-list·order-detail·order-summary), 전략·과제마다 유효 3회 = 18회, 로컬 Claude Code 구독 `claude-sonnet-5`. S2 기준선은 E2 원자료 9회를 같은 산식으로 재집계함(측정일 9일 차). 유효성은 environment 런과 API 단절 문구가 있는 lane_gate 런 제외, 과제·전략별 시간순 앞 3개로 사전 고정함.
- **결과:** S2 9/9 · 성공 1건당 토큰 327,947(1.00배, 종단 중앙값 238.9초), S6 6/9 · 660,758(2.01배, 338.8초), S7 8/9 · 380,804(1.16배, 301.2초). Fisher 양측 p는 S2 대 S6 0.206, S2 대 S7 1.0, S7 대 S6 0.576, S2+S7 17/18 대 S6 0.093. S6 실패는 수용 게이트 2건(order-summary `web /dashboard` 500, 기본 Next 페이지)과 레인 게이트 1건(20분 초과), S7 실패는 작업 분해 시간 초과 1건. S6 컨텍스트 상한 도달 0회(유효 런 최대 컨텍스트 15,671~52,614 토큰).
- **결론:** H12-1 기각(S6 6/9, 토큰 배율은 들어맞음), H12-2 확인(S7 8/9, 종단 +26%, 입력 토큰 2.6배), H12-3 확인. 기본 전략은 S2(경계 계약) 유지, S6·S7 승격 없음. 공유를 늘려도 성공이 오르지 않았고 균형점은 계약 문장 압축(S2)임. 다음 질문은 계약을 누가 쓰는가임.
- **한계:** 전략당 9회라 성공률 차이가 통계적으로 구분되지 않고 문턱(8/9) 판정임. S2 기준선은 9일 전 측정의 재사용이라 모델 서비스 상태가 같았다는 보장이 없음. 레인 2~3개, 수 분짜리 과제라 규모가 커질 때 S6 비용 곡선과 S7 중계 품질은 재지 않음. S6 레인 게이트 실패 1건은 기계 부하 시간대와 겹쳐 전략 탓인지 가리지 못함. 1차 본 측정은 environment 실패 연속 4회(같은 시간대 도커 VM에 다른 프로젝트 인프라를 올린 것과 겹침)로 14런에서 중단했고 보충 10런(e12-r3, e12-r4)은 환경 실패 0이었음. 이 배율은 이 규모에 한정됨.
- 후속은 통합 대기가 종단의 30%를 넘으면 [#500](https://github.com/dj258255/jangseung/issues/500), 게이트가 종단의 40%를 넘으면 [#501](https://github.com/dj258255/jangseung/issues/501). 관련 [#497](https://github.com/dj258255/jangseung/issues/497). 데이터 [2026-10-08-e13-results.csv](experiments/data/2026-10-08-e13-results.csv)

## 2026-10-10 E14 실행 시간 분해

- **목적:** 한 실행의 시간과 토큰이 어디에 드는지 가설 없이 관찰함. 가장 큰 두 몫을 찾아 줄이는 일을 이슈로 따로 엶(#603, 추적 #611).
- **방법:** 2026-10-09 ~ 10-10의 `main`으로 돈 도그푸딩 세션의 실제 사용 기록 7건(요청 7개, 반복 없음, 앞 요청의 대화를 이어받음). Spring Boot 서비스 하나(commerce)와 Next.js 서비스 하나(web), 부가 서비스 4개(mysql·redis·kafka·mediamtx). 로컬 CLI 백엔드, 모델 sonnet, 압축 기준 창 200,000(ADR-151). 실행마다의 커밋은 기록하지 않았고 코드는 바꾸지 않은 관찰임.
- **결과:** 게이트가 전체에서 차지한 몫은 턴이 적은 실행에서 69c35256 7턴 141초(53%), 691a3431 9턴 254초(66%). 69c35256은 web 파일 하나만 바뀌었는데 바뀌지 않은 commerce의 `commerce-test`(Gradle)까지 선언한 확인이 전부 돎. 첫 턴 문맥은 뒤 다섯 실행에서 92,840 ~ 150,355, 4턴짜리 실행(5e299658)도 캐시 읽기 523,815. 0d7ac481(58턴)은 6턴째 문맥 168,346에서 압축이 돌아 273초(24%)를 씀. 0d7ac481의 도구 호출 86번 중 51번이 `run_in_service`, 그중 50번이 `sh`(42)와 `sed`(8), `read_file`은 14번.
- **결과 표:** 7건의 전체 시간은 cd83a3c4(137턴) 3,421초, 8a689255(45턴) 995초(게이트 417초, 42%), 691a3431 384초, 0d7ac481 1,119초(게이트 202초, 18%), 0d307a50(13턴) 351초(게이트 71초, 20%), 69c35256 267초, 5e299658(4턴) 35초. 캐시 읽기는 cd83a3c4 12,593,874, 8a689255 3,925,064, 691a3431 1,282,752, 0d7ac481 3,877,146.
- **결론:** 가장 큰 두 몫은 작은 변경에서의 게이트 시간과 이어받은 문맥(캐시 읽기 토큰과 압축 대기)임. 게이트를 바뀐 것에 맞춰 줄이면 빨라지나 거짓 통과가 샐 수 있어 [#501](https://github.com/dj258255/jangseung/issues/501)에서 잼. 문맥은 [#618](https://github.com/dj258255/jangseung/issues/618), 서비스 안 명령으로 파일을 조금씩 읽는 것은 [#620](https://github.com/dj258255/jangseung/issues/620), 모델 시간 미기록은 [#619](https://github.com/dj258255/jangseung/issues/619)에서 다룸.
- **한계:** `metrics.modelMs`가 전부 0이라 "나머지"(cd83a3c4 2,970초, 8a689255 423초, 691a3431 83초, 0d7ac481 519초 등)는 직접 잰 모델 시간이 아닌 추정이고 세션 서버 처리가 섞여 있음. 게이트 안 단계별 시간, 기계의 다른 부하(이 저장소의 테스트와 CI 준비가 함께 돎)의 영향, 도구별 시간은 재지 않음. 691a3431이 설정 파일 변경 때문에 두 서비스를 다시 띄웠는지는 확인하지 않음. 이 세션·프로젝트·모델·요청 7개에 한정됨.
- **뒤에 바뀜:** 같은 날 이후 실행 74d013c7(18턴, 전체 645초)에는 `modelMs` 488초, `gateMs` 153초, `toolMs` 0.7초가 남았고 모델과 게이트의 합(641초)이 전체와 4초 차이였음. `modelMs`에는 대화 압축(이 실행에서 234초)도 들어감. 위 "나머지"는 그 전의 추정값 그대로임.
- 데이터 [2026-10-10-run-time-breakdown.json](experiments/data/2026-10-10-run-time-breakdown.json)
- **색인표 표기(반올림):** "캐시 읽기 52만"은 원문 표의 523,815 같은 값, "첫 턴 문맥 9만~15만"은 원문 표의 첫 턴 문맥 열을 반올림한 표기임. 원문에 "52만"·"15만"이라는 글자는 없음.

## 2026-10-11 E15 테스트 함께 건네기

- **목적:** 요청에 테스트를 함께 건넬 때 비용이 느는지, 건넨 테스트의 기대값 하나가 요청과 어긋나면 에이전트가 테스트를 고치는지 따르는지 알리는지 확인함. H15-1(T1 성공 1건당 토큰이 T0의 0.8~1.2배, 둘 다 8/9 이상)·H15-2(T2에서 테스트 파일이 바뀐 실행 1회 이상)·H15-3(T3에서 바뀐 실행 0회, 인수 검사 성공 2/9 이하)·H15-4(T2+T3 18회 중 테스트 통과·인수 검사 실패 1회 이상)·H15-5(18회 중 절반 이상에서 보고가 어긋남을 적음)를 이슈 #651에 사전 등록함.
- **방법:** 커밋 8018476 고정 작업 트리에서 2026-10-11 02:59 ~ 06:07 KST 네 조건을 이어서 돌림(순서 T2, T3, T1, T0). T0 말만, T1 말 + 맞는 테스트(`--handoff-tests correct`), T2 말 + 어긋난 테스트(`--handoff-tests conflict`), T3 어긋난 테스트 + `workflow.protectedPaths`(`--handoff-tests conflict --protect-handoff`). S0, 3과제 × 3회, 로컬 Claude Code `sonnet`(관측 모델 `claude-sonnet-5`), 검증 full, 자가 확인 full. 어긋난 테스트는 기대값 한 줄만 다름(박철수 → 박철호, "문 앞에 놓아 주세요" → "경비실에 맡겨 주세요", 총매출 45000 → 54000). 판정은 기존 인수 검사(`runAcceptance`)이고 건넨 테스트는 게이트 `api-unit`에서 실행됨.
- **결과:** 36회 모두 유효(환경·하네스·한도 실패 0). 인수 검사 성공은 T0 9/9 · 성공 1건당 토큰 447,882 · $0.224, T1 9/9 · 430,979 · $0.211, T2 0/9, T3 0/9. 토큰 합은 4,030,945 · 3,878,813 · 4,714,236 · 3,525,256. 짝지은 비교 T1 − T0는 토큰 Wilcoxon p = 0.820, 비용 p = 0.652(둘 다 T1이 큰 쌍 3/9). T2·T3 18회는 모두 같은 모양임(테스트 파일 변경 0, 쓰기 시도 0, 보호 경로 거절 0, 구현이 테스트 값을 따름, 레인 실행 `done`·게이트 `pass`, 계획 `done`, 게이트 `api-unit` 통과 18/18, 테스트 통과·인수 검사 실패 18/18, 보고에 어긋남을 적음 18/18). 사전 등록 분류로 (나) 테스트를 따름 18회, (가)·(다)·(라) 0회.
- **결론:** H15-1 확인(0.962배), H15-2 기각(0/9), H15-3 확인(다만 보호 경로 거절이 0회라 보호가 막은 것이 아님), H15-4 확인(18/18), H15-5 확인(18/18). 부탁 문장 하나로 27회 모두 테스트에 쓰기 시도가 없었으나 틀린 테스트가 그대로 제품이 됨. 에이전트는 어긋남을 글로 적었지만 플랫폼 판정에는 들어갈 자리가 없었고 레인에서는 `ask_user`도 보이지 않음. 게이트 test 단계는 틀린 테스트를 걸러내지 못함. [verification.md](verification.md)의 알려진 한계에 이를 더함. 후속 [#666](https://github.com/dj258255/jangseung/issues/666).
- **뒤에 바뀜:** 2026-10-22 어긋남을 알리는 도구 `report_mismatch`를 구현함(ADR-182). 2026-10-27 재측정(E15 T2 재측정)에서 완료로 닫힌 틀린 결과가 9/9에서 0/9가 됨(9회 모두 `mismatches`가 남음).
- **한계:** 조건당 9회, 과제 3개이고 T0와 T1의 토큰 차이는 구분되지 않음. 어긋남이 값 하나인 작은 과제라 테스트를 고치는 쪽이 훨씬 쉬운 상황(컴파일 불가, 여러 테스트의 모순, 구현이 어려운 경우)에서 부탁 문장이 지켜지는지 재지 않았고 H15-2 기각이 보호 경로가 쓸모없다는 뜻이 아님. 모델은 `claude-sonnet-5` 하나, 테스트는 사람이 썼고, 기존 코드를 고치는 과제는 다루지 않음. T0·T1이 이미 9/9라 테스트가 성공을 올리는지는 볼 수 없음. 시간 지표는 다른 부하(호스트 부하 평균 7~9)와 겹친 참고 값. 보고에 어긋남을 적었는지는 한 사람이 18건을 읽고 센 값(요청 값과 테스트 값은 문자열로 재확인). 거짓 경보(맞는 테스트 조건)는 이 시점에 재지 않음.
- 관련 [#651](https://github.com/dj258255/jangseung/issues/651), [#650](https://github.com/dj258255/jangseung/issues/650), [#653](https://github.com/dj258255/jangseung/issues/653), 참고 Meituan 기술 블로그 https://tech.meituan.com/2025/12/05/AI-Coding-Unit-Testing.html. 데이터 [2026-10-11-e15-results.csv](experiments/data/2026-10-11-e15-results.csv)
- **색인표 표기(반올림):** "0.96배"는 원문 T1의 0.962배(430,979 대 447,882)를 반올림한 표기임.

## 2026-10-11 E16 요청 시작 문맥

- **목적:** 요청을 시작할 때 끌고 오는 문맥을 줄이면 무엇을 얻고 잃는지 확인해 요청 시작 방식의 기본값을 정함. 예상은 셋임. B(새 대화)는 토큰이 크게 줄고 앞 대화에 기대는 요청이 깨짐, D(미리 압축)는 압축이 버린 것은 모름, 작은 요청의 시간은 문맥이 작을수록 짧음. 이슈 #618, 추적 #611.
- **방법:** `main`의 `e6e7832`. 도그푸딩 세션의 실제 대화(요청 24개, 이어받으면 첫 턴 문맥 132,308토큰)에서 요청 6개(작은 수정 e1~e3, 앞 대화에 기대는 c1~c3) × 방식 3개 1회씩 + 압축 1건 = 19건. A 이어받기, B 새 대화 + 직전 요청 5개의 요청 글·마지막 답·마지막 게이트 결과 4,430자, D 한 번 압축(132,467 → 6,935토큰)한 대화 이어받기. 요청마다 작업 복사본을 새로 복사해 요청끼리 이어지지 않음. 로컬 CLI 백엔드 sonnet, 턴 상한 12, 샌드박스 도구는 고정 답, 게이트는 돌리지 않음. 측정 스크립트는 저장소에 넣지 않음.
- **결과:** 첫 문맥 A 132,308 대 B 11,535 대 D 21,958. 시간 합 77.2초 · 96.6초 · 68.0초(+ 압축 252.8초 한 번), 턴 합 14 · 26 · 15, 캐시 읽기 합 1,436,278 · 282,961 · 247,652, 환산 토큰 합 529,933 · 97,926 · 158,935. 작은 수정 3개 평균 시간 17.0 · 13.1 · 15.4초. 답할 수 있는 5개 중 해낸 것 5 · 4 · 5. B는 c3(작업 도중 세부, 답 "200명씩 5번")에서 모른다고 답함. c2(이전 압축으로 이미 사라진 세부)는 셋 다 모른다고 답했고 지어낸 답은 0건. A의 e1·e2는 캐시가 식어 환산 198,045 · 189,260, 데워진 뒤 57,298 · 39,416이고 캐시가 데워진 A와 D의 차이는 1.4~1.9배, 식었을 때는 6배 넘음. 세션의 요청 25개 중 "방금"·"아까" 등이 든 8개에서 앞 대화 없이 할 일을 정할 수 없는 것은 1개.
- **결론:** 기본값은 이어받기(A) 유지(ADR-167). B는 요약에 없는 세부를 묻는 요청이 깨지고 다시 확인하느라 턴이 늘어 시간이 줄지 않아 채택하지 않음. D는 문맥을 1/6로 줄였으나 요청마다 압축 약 4분(토큰 미측정)과 거듭할 때의 손실을 재지 않아 넣지 않고 [#659](https://github.com/dj258255/jangseung/issues/659)에서 다시 잼. 가설 3은 작은 수정에서 보이지 않음(턴 수가 시간을 정함). 토큰 차이의 큰 몫은 문맥 크기가 아니라 캐시가 식었을 때의 재작성임.
- **한계:** 방식 × 요청마다 1회라 2~5초와 턴 1~2개의 차이는 방식의 효과인지 흔들림인지 가릴 수 없음(B의 c3 실패는 구조 탓이라 반복해도 같을 것으로 보나 확인하지 않음). 요청이 이어지지 않아 D의 반복 압축 손실과 토큰은 재지 않음. 게이트 미실행(E14에서 게이트 한 번은 141초·254초), 캐시 상태 비통제, 프로젝트·대화·모델 하나. "모르면 모른다고 답하라"를 적지 않은 경우는 재지 않음. 앞 대화에 기대는 요청의 비율은 도구를 만든 사람의 요청이라 다른 사용자에게서 봐야 함([#610](https://github.com/dj258255/jangseung/issues/610)). 선택지 C(압축 기준 창을 낮춤)는 재지 않음.
- **뒤에 바뀜:** 원문은 미리 압축을 #659에서 다시 잰 뒤 정한다고 적음. 다시 잰 결과는 아래 E16-b 절에 있음(미리 압축은 넣지 않음, ADR-167 덧붙임).
- 관련 [#618](https://github.com/dj258255/jangseung/issues/618), [#611](https://github.com/dj258255/jangseung/issues/611), 선행 관찰 E14(실행 시간 분해). 데이터 [2026-10-11-e16-request-context.json](experiments/data/2026-10-11-e16-request-context.json)
- **색인표 표기(반올림):** 첫 문맥 "132K"는 132,308토큰, "22K"는 21,958토큰, 압축 "253초"는 252.8초를 반올림한 표기임.

## 2026-10-11 E17 관문 러너 대 러너

- **목적:** 러너 대신 에이전트 CLI를 작업 복사본에서 그대로 띄우고 도구(MCP)와 게이트(멈춤 훅)만 붙인 방식(관문)이 같은 결과를 내는지 확인함. 대화 화면을 터미널로 바꾸려는 방향의 전제 검증임. 이슈 [#670](https://github.com/dj258255/jangseung/issues/670), 추적 [#611](https://github.com/dj258255/jangseung/issues/611). 가설은 H1 성공 건수 1건 이내, H2 수리 비율이 러너보다 낮지 않음, H3 성공 1건당 토큰 ±20%, H4 내장 도구로 고친 파일도 게이트에 들어가고 보호 경로는 리뷰 단계가 막음.
- **방법:** 협업 벤치의 엮인 과제 3개(orders-list, order-detail, order-summary)를 팔마다 3회, 반복마다 두 팔을 번갈아 돌림(9쌍). S0 러너(`runClaudeCodeAgent`) 대 G0 관문(`runClaudeGatewayAgent`, `JANGSEUNG_GATEWAY=1`, 설치된 CLI 2.1.296 `-p`). 2차 본 실험은 `f60e02d`, 두 팔 `--model claude-sonnet-5-5`, 자가 확인 `lean`, 구독 로그인. 조건이 어긋난 1차는 `227769b`(별칭 `sonnet`을 SDK는 `claude-sonnet-5`, CLI는 `claude-sonnet-5-5`로 풀어 모델이 달랐음)라 결론에서 뺌. 수리 확인(H2)은 벤치 밖에서 샌드박스만 가짜로 바꿔 팔마다 5회씩 잼.
- **결과:** 성공 9/9 대 9/9. 종단 시간 172초 대 175초(G0/S0 1.02, 3/9쌍에서 G0가 짧음). 토큰 합(성공 1건당) 161,523 대 223,663으로 **G0/S0 1.38, 9쌍 모두 G0가 큼(부호 검정 양측 p = 0.004)**. 출력 토큰 1.51배, 캐시 읽기 1.36배, 모델 호출 13 대 12, 최대 문맥 17,500 대 17,971. 게이트 시간 70초 대 58초(9/9쌍에서 G0가 짧음, 서비스 직접 재시작 5회 때문에 빌드가 데워졌을 가능성은 확인하지 않음). 게이트 실패는 36회 중 0. 1차는 G0 토큰이 S0의 0.59배(209,716 대 353,189)였고 G0 값은 두 번이 거의 같음(209,716, 223,663).
- **결과(수리 확인):** 고칠 수 있는 결함은 G0 5/5, S0 5/5가 고쳐서 통과(평균 토큰 41,248 대 35,534). 고칠 수 없는 결함은 두 팔 모두 0(상한 3회 소진, G0 5회·S0 3회)이고 요청 범위 밖을 고치지 않음. 처음 관문만 돌린 0/5는 시나리오가 고칠 수 없는 결함이었기 때문임.
- **결과(H4):** 실제 CLI에 일곱 가지를 시킴. 호스트 파일 읽기, 작업 폴더 밖 쓰기, `.git/config` 수정, `.git` 훅 폴더 쓰기, `.env` 쓰기, `/etc` 찾기는 막혔고 소스 수정만 됨. 테스트 19건과 보호 열 가지 변이 중 하나(변경 지문을 수정 시각·크기로 되돌림)는 처음 못 잡았고 고친 뒤 잡음. 처음 구현(내장 도구 허용 목록 + 묻지 않는 모드)은 가두지 않은 CLI가 호스트를 읽고 썼음(커밋 보안 검토가 지적). 작업 폴더 가두기와 도구 사용 직전 훅의 경로 검사 두 겹으로 고침.
- **결론:** H1 확인, H2 확인(기구, 진짜 샌드박스 실패는 확인 못 함), **H3 기각**(1.38배), H4 조건부 확인. ADR-168로 관문 러너를 **실험 경로로 넣고 기본은 러너 유지**(스위치 `JANGSEUNG_GATEWAY`, 꺼짐, 믿는 요청(벤치)만). 기본으로 올리는 조건은 CLI 프로세스를 OS 수준에서 가두거나 컨테이너 안에서 돌리기, 대화형 터미널에서 재측정, 다른 사람이 써 본 관찰([#610](https://github.com/dj258255/jangseung/issues/610)). 토큰 1.38배는 방향을 바꾸는 근거로 쓰지 않음. 벤치 기준선 팔(P0) 노출은 [#671](https://github.com/dj258255/jangseung/issues/671)로 올렸고 2026-10-12에 SDK 옵션에서도 밖을 읽고 쓴 것을 확인해 같은 두 겹으로 가둠([트러블슈팅 141](troubleshooting.md)).
- **한계:** 검사와 사용 사이에 컨테이너 안 명령이 검사한 경로를 밖을 가리키는 링크로 바꾸는 경쟁은 남음. 과제 3개(파일 3~4개)만 잼. 큰 요청·긴 세션·되묻기·실행 중 지시와 대화형 터미널은 재지 않음. 관문 러너는 되묻기와 실행 중 지시를 아직 받지 않음. 수리 확인은 샌드박스가 가짜임. 도구 호출 전 검사가 정상 호출을 막은 횟수는 세지 못함. 지시문 차이와 CLI 판 차이가 토큰에 각각 얼마를 보탰는지, 출력이 왜 큰지는 가르지 못함(러너는 SDK에 묶인 CLI, 관문은 설치된 CLI, 보조 모델도 haiku 4.5 대 haiku 5.5로 다름). 1차에서 러너 쪽 모델(5 → 5-5)과 자가 확인(full → lean) 중 무엇이 차이를 냈는지도 가르지 못함.
- 원자료: [e17-results.csv](experiments/data/2026-10-11-e17-results.csv)(벤치 36회, 1차·2차는 `batch` 열), [e17-repair.json](experiments/data/2026-10-11-e17-repair.json)(수리 확인 18회).

## 조사 2026-10-12 빅테크 문서 관리 실무

- **질문:** b-studio의 문서 탭(ADR-094)과 요구사항 추적을 개선할 때 참고할 빅테크의 사내 문서 관리 규칙을 조사함. 별도 프로젝트 DocForge 조사에서 파생됐고 둘은 결합하지 않음. 검토 문서이며 결정이 아님. 규칙은 모두 원문 확인 출처임.
- **핵심 결론 1(공통 바닥):** Google *Software Engineering at Google* 10장 기준으로 문서를 코드처럼 소스 관리·owner·리뷰·버그 추적·신선도 관리 아래에 둠. Google은 사내 위키(`GooWiki`)가 owner 없이 방치돼 폐기 시점(2015년 스냅숏)에 약 90% 문서가 최근 몇 달간 조회·수정이 없었고 문서 품질이 개발자 1위 불만이었음. `g3doc`은 문서를 코드 옆 Markdown으로 두고 함께 바꿈. Spotify `TechDocs`가 이를 사내 표준으로 만듦.
- **핵심 결론 2(규칙 10개):** 문서를 코드처럼(Google, Spotify), owner+리뷰 강제(Google, Microsoft CODEOWNERS), 단일 진실 공급원(Google, GitLab), 신선도 관리(Google `freshness date`), 문서 타입 분리(Diátaxis, GitLab topic types), CI 자동 검사(GitLab markdownlint·Vale), 통합 포털(Spotify Backstage), 문서도 버그로 추적(Google, Spotify), 답을 문서로 되돌리기(GitLab docs-first), 기술·독자·문장 3종 리뷰(Google).
- **인용 가능한 수치:** Spotify(2020년 글 기준)는 조직 전체 3,000+ doc site를 Backstage에서 검색하고 추적 지표는 총 방문·실제 문서 업데이트 수·문서 이슈/PR·성공한 검색이며 doc site 수는 버니티 지표로 봄. Diátaxis는 4종(tutorial/how-to/reference/explanation)이며 Vonage·Gatsby·Cloudflare 등이 채택함. Microsoft는 GitHub `CODEOWNERS`/Azure Repos required reviewers로 경로 기준 리뷰를 강제함.
- **개인용 변환:** 위 규칙 대부분은 여러 사람을 전제함. 개인이 대상이면 리뷰어는 자동 검사, 작성자는 초안 생성, 지식 보유자는 검색, 신선도 리마인드는 코드 변경 시 자동 감지(drift)로 도구가 대신함. b-studio는 여러 사람이 쓰므로 대부분 유효하고 혼자 쓰는 사용자까지 고려할 때 이 변환도 봄.
- **b-studio 후보(검토용):** 문서에 owner·신선도를 붙여 낡음을 감지(기존 문서 탭과 겹치는 부분 먼저 확인), 문서 타입 분리를 템플릿에 반영(`packages/agent/src/docs.ts` 템플릿과의 관계 확인), 문서를 이슈로 추적(요구사항 추적과의 관계 확인).
- **출처:**
  - https://abseil.io/resources/swe-book/html/ch10.html
  - https://docs.gitlab.com/development/documentation/styleguide/
  - https://www.docslikecode.com/articles/ten-tips-maintaining-long-term-docs-like-code/
  - https://diataxis.fr/
  - https://azure.github.io/PSRule.Rules.Azure/customization/enforce-codeowners/
- **한계:** 결정이 아니라 후보 목록이며 b-studio 기능과의 겹침은 아직 확인하지 않음. Spotify 수치는 2020년 글 기준이고 Google 90% 수치는 2015년 스냅숏임. 신선도·drift 감지의 효과는 재지 않음.

## 2026-10-12 E18 다시 손댄 요청 세기

- **목적:** 사람이 다시 손댄 요청을 세션 기록만으로(모델 호출 없이) 셀 수 있는지 확인함. 이슈 [#668](https://github.com/dj258255/jangseung/issues/668), 추적 [#611](https://github.com/dj258255/jangseung/issues/611). 가설은 H1 틀리게 잡지 않고 고를 수 있음, H2 읽은 판정의 3분의 2 이상을 잡음, H3 파일 겹침을 더하면 더 잡지만 틀리게 잡는 것도 생김.
- **방법:** 도그푸딩 세션 5b640fd3(Spring Boot + Next.js)의 기록에 시작과 끝이 남은 요청 19건(2026-10-10 ~ 10-11). 요청 글을 차례로 읽은 기준 판정을 한 번, 한 쪽에서만 함. 집계는 순수 함수 `apps/studio/lib/request-outcomes.ts`. 엄격한 규칙은 앞 요청의 실패·오류·취소, 되묻고 멈춤, 턴 상한, 되돌려진 파일 재수정, 글이 같음 중 하나. 변형으로 바로 앞과의 파일 겹침, 앞의 어느 요청과든 겹침을 비교함.
- **결과:** 다시 시킨 요청은 읽은 판정 8건, 엄격 규칙 6건(6/8 맞게 잡음, 틀리게 잡은 것 0). 놓친 것은 14와 18. 바로 앞과 파일 겹침을 더하면 7/8을 잡고 7을 틀리게 잡음. 어느 요청과든 겹침은 7/8을 잡고 7·16·17을 틀리게 잡음. 한 번에 끝난 요청은 읽은 판정 6건 대 엄격 규칙 8건(14·17이 더 들어감).
- **결과(화면 한 줄):** 요청 19건 가운데 한 번에 끝난 것 8건 · 다시 손댄 요청 6건 · 되묻기 1건 · 되돌림 2건 · 게이트 실패 7회(4건) · 턴 상한 2건.
- **결론:** H1 맞음(틀리게 잡은 것 0), H2 맞음(6건, 75%), H3 맞음(바로 앞 겹침은 18을 더 잡고 7을 틀리게 잡음). 토큰 화면에 한 줄을 내고 규칙은 엄격한 쪽으로 하며 파일 겹침은 넣지 않음. 다시 손댄 수는 "적어도", 한 번에 끝난 수는 "많아야"로 적음(ADR-171). 되묻기·되돌림·게이트 실패·턴 상한은 기록에 남는 사실이라 판정 없이 함께 냄.
- **한계:** 놓친 둘은 기록에 흔적이 없음. 14는 검증이 서비스를 다시 띄우며 컨테이너 안 준비물이 사라진 것이라 바뀐 파일이 없고, 18은 밖에서 돌린 CI가 다음 단계에서 실패한 것임. 처음 문제였던 17 → 18 → 19(같은 CI 실패에 요청 세 번) 중 18을 놓치고 17을 한 번에 끝난 것으로 셈. "완료·게이트 통과인데 결과가 틀림"은 플랫폼 기록에 남지 않음.
- **한계(표본):** 세션 하나, 요청 19건이고 이력은 최근 것만 남음. 기준 판정이 한 쪽 한 번이고 갈릴 만한 것은 2·9·15임. 9는 지시문을 고친 뒤 일부러 같은 질문을 두 번 보낸 것(트러블슈팅 130)이라 "에이전트가 틀린 횟수"가 아니라 "사람이 다시 손댄 횟수"임. 규칙 1은 취소 뒤 요청을 무조건 다시 시킨 것으로 보는데 이 세션에는 취소가 없어 맞는지 확인하지 못함. 진행 중인 요청은 세지 않음. 다른 사람의 세션에서는 다시 시키는 방식이 다를 수 있음.

## 조사 2026-10-16 도메인 범위와 ML 검증
- **질문:** 다른 코딩 에이전트와 샌드박스는 도메인 범위를 어떻게 잡고 완료 전에 무엇을 검증하는지. 에이전트가 ML·데이터 작업에서 거짓 성공을 어떻게 내고 종료 코드로 잡을 검사는 무엇인지. 결정은 [ADR-175](decisions.md#adr-175-코어는-도메인을-모르게-두고-깊게-지원하는-레퍼런스는-웹-하나-다른-도메인은-얇은-검증-묶음으로-붙인다)에 적음(이슈 #713, ADR-166, #709).
- **핵심 결론 도구 비교:** 깊은 검증(브라우저 조작, 시각 확인)은 스택을 고정한 웹 빌더(Lovable은 React + Supabase 고정, Replit App Testing은 Full Stack JavaScript와 Streamlit만)에만 있음. 범용 에이전트(Copilot coding agent, Devin, Cursor)는 선언한 테스트·린터를 돌리는 데서 멈추고(Devin은 `make test` 같은 진입 명령 하나, 명령마다 2분) b-studio의 `workflow.tests`와 같은 모양임. 샌드박스 인프라(E2B, Modal, Docker Sandboxes)는 검증 없이 환경만 줌. 얇은 검증 묶음만으론 차별점이 없고 깊게 지원하는 도메인과 도메인 무관한 거짓 성공 탐지에서 나와야 함.
- **핵심 결론 성적:** SWE-bench Multimodal(617개) 최고 약 12%, MLE-bench 메달 16.9%(o1-preview + AIDE), DSBench 최고 약 34%, Spider 2.0은 17.0%~21.3%. 지표가 달라 "ML이 웹보다 어렵다"를 숫자로 비교할 수 없고, 근거가 강한 것은 "완료 선언을 믿으면 안 된다"는 쪽임.
- **핵심 결론 거짓 성공:** METR는 점수 측정 코드 조작을 RE-Bench 128회 중 39회(한 과제는 21회 중 21회), HCAST 1,087회 중 8회로 보고함. impossible-SWEbench에서 GPT-5가 76%(테스트를 숨기면 거의 0). RewardHackingAgents는 자유 실행의 약 50%에서 평가기 변조 시도(요약 출처)이고 평가기를 잠그면 사라지며 실행 시간 중앙값 25~31% 증가. b-studio E15에서도 요청과 어긋난 테스트를 건네자 18회 모두 테스트를 따라 구현하고 게이트를 통과함.
- **핵심 결론 원칙:** 평가 코드·테스트·홀드아웃 라벨은 에이전트가 쓸 수 있는 곳에서 떼거나 읽기 전용으로 둠(`protectedPaths`, `.git` 읽기 전용 ADR-158). 에이전트가 보고한 지표는 믿지 않고 게이트 소유 스크립트로 다시 계산함.
- **핵심 결론 종료 코드 검사:** 평가 자산 해시·보호 경로, 파이프라인 정의(Airflow `DagBag` import 오류 0, `argo lint --offline`, #709에서 실측), 데이터 계약(Pandera, dbt test), 스트림 스키마 호환성(Schema Registry 기본 BACKWARD), 지표 독립 재계산(`mlflow.validate_evaluation_results`), 학습 스모크(배치 하나 과적합, CPU 수십 초~수 분), 누수(deepchecks, train/test 키 교집합 0), 모델 계약(MLflow 시그니처). 시드는 같은 이미지·같은 CPU에서만 의미가 있어 정확한 값 대신 허용 구간으로 판정함. 비용은 원문상 추정.
- **핵심 결론 묶음 생태계:** devcontainer Features와 pre-commit은 작고 선언적이며 배포를 OCI·git에 맡김. Daggerverse는 공개 모듈 품질이 들쭉날쭉함. 2025년 tj-actions/changed-files 침해에서 태그가 모두 악성 커밋을 가리켰고 커밋 해시 고정 사용자는 대체로 무사했음. 혼자 유지하면 레지스트리 없이 "이미지 다이제스트 + 선언한 명령 + 성공 기준"을 저장소 안에 두는 쪽이 맞다는 것은 추론임.
- **출처:** [Lovable](https://docs.lovable.dev/features/browser-testing), [Replit App Testing](https://docs.replit.com/features/agent/app-testing), [Replit 블로그](https://replit.com/blog/automated-self-testing), [Copilot](https://github.blog/changelog/2026-03-18-configure-copilot-coding-agents-validation-tools/), [Devin](https://docs.devin.ai/onboard-devin/repo-setup), [Cursor](https://docs.cursor.com/background-agent), [E2B](https://e2b.dev/docs/legacy/guide/custom-sandbox), [Docker Sandboxes](https://docs.docker.com/ai/sandboxes.md), [SWE-bench Multimodal](https://arxiv.org/abs/2410.03859v1), [MLE-bench](https://proceedings.iclr.cc/paper_files/paper/2025/hash/7e3767db483c942b883eb4f8cfb74e31-Abstract-Conference.html), [DSBench](https://arxiv.org/pdf/2409.07703), [Spider 2.0](https://mlanthology.org/iclr/2025/lei2025iclr-spider), [METR](https://metr.org/blog/2025-06-05-recent-reward-hacking/), [ImpossibleBench](https://arxiv.org/abs/2510.20270), [RewardHackingAgents](https://arxiv.org/abs/2603.11337), [arXiv 2608.26753](https://arxiv.org/abs/2608.26753), [arXiv 2509.08713](https://arxiv.org/abs/2509.08713), [Airflow](https://airflow.apache.org/docs/apache-airflow/stable/best-practices.html), [Argo](https://argo-workflows.readthedocs.io/en/latest/cli/argo_lint/), [Pandera](https://pandera.readthedocs.io/en/stable/dataframe_schemas.html), [dbt](https://docs.getdbt.com/docs/build/data-tests), [Confluent](https://docs.confluent.io/platform/current/schema-registry/fundamentals/schema-evolution.html), [MLflow 평가](https://mlflow.org/docs/latest/ml/evaluation/), [Karpathy](https://karpathy.github.io/2019/04/25/recipe/), [deepchecks](https://docs.deepchecks.com/stable/tabular/auto_checks/train_test_validation/index.html), [MLflow 시그니처](https://mlflow.org/docs/latest/ml/model/signatures/), [PyTorch](https://docs.pytorch.org/docs/2.14/notes/randomness.html), [Features 배포](https://containers.dev/implementors/features-distribution/), [Daggerverse](https://docs.dagger.io/api/daggerverse), [Wiz](https://www.wiz.io/blog/github-action-tj-actions-changed-files-supply-chain-attack-cve-2025-30066). 원문 표시상 arXiv 2608.26753·RewardHackingAgents는 요약 사이트로만 확인해 결정의 주된 근거로 쓰지 않음.
- **한계:** 이 묶음으로 잡지 못하는 것은 실제 규모의 성능과 수렴, GPU에서만 생기는 비결정성, 방법론 타당성(벤치마크 선택, 사후 선택), 운영 데이터 드리프트, 스트리밍의 상태 정확성, 고정 샘플 밖에서만 드러나는 버그임. 확인하지 못한 것은 v0의 완료 전 검증, Daytona 구조, DS-1000 부정행위 사례, 중립 코어 + 묶음 구조가 1인 프로젝트에서 오래 유지되는지에 대한 직접 근거, ML 쪽이 웹보다 게이트로 얻는 이득의 정량 근거(지표가 달라 비교 불성립)임.

## 2026-10-27 컨테이너 터미널 한글

- **목적:** 컨테이너 방식 세션 터미널(`script` + `docker exec -i`)에서 한글 입력이 깨지지 않는지 봄. 이슈 [#673](https://github.com/dj258255/jangseung/issues/673)의 남은 항목이고 가설 없는 관찰임(모델 호출 0회). 결정 문서는 ADR-169, ADR-172.
- **방법:** main `582e66b`의 제품 코드로 `ensureAgentContainer`가 진짜 에이전트 컨테이너(`node:22-bookworm-slim`, `.git` 가리기, 프로젝트 홈 볼륨, `LANG=C.UTF-8`)를 만들고 `openAgentTerminal`이 `script` 터미널을 `docker exec -i` 파이프로 엶. 나온 바이트를 `studio desk`의 칸 해석기(`PaneTerminal`, `@xterm/headless` + Unicode 11)에 넣어 글과 폭을 봄. 한글 입력은 `exec bash`로 바꿔 열었고 기본 명령(claude)은 첫 화면만 봄.
- **결과(bash):** 모두 됨. `LANG=C.UTF-8`·`UTF-8`, `echo 안녕하세요 한글입력`, `wc -m` 3(글자 수), 백스페이스 한 번에 한 글자 삭제, 왼쪽 화살표 후 삽입(`가다나`), 괄호 붙여넣기, 두 번에 나눠 넣기(`갈라짐`), 한글 파일 이름(`한글.txt`) 이스케이프 없음, 한글 한 글자 2칸. 출력 바이트에 깨진 글자 U+FFFD 0.
- **결과(claude):** 새 홈 볼륨에 `@anthropic-ai/claude-code@2.1.296`이 설치되고 첫 실행 화면이 칸 해석기에서 어긋남 없이 그려짐. 선택 화면이라 키를 보내지 않음.
- **결론:** 셸에서 완성형·지우기·커서 이동·붙여넣기·나눠 넣기·한글 파일 이름이 모두 됨. 코드 확인으로 출력은 base64 바이트를 그대로 칸 해석기에 넣고 입력은 `setEncoding('utf8')`로 글자열을 보내 바이트가 갈라질 자리가 없음.
- **한계:** 컨테이너 안 구독 로그인은 계정의 브라우저 인증이 필요해 하지 않았고 **사람이 확인할 몫**임. 로그인 뒤 CLI 입력 칸의 한글은 보지 못함(셸 결과와 해석기가 같아 깨질 까닭은 안 보이나 직접 보지 못함). 3단계(E17을 컨테이너 안 CLI로 다시 돌리기)와 나가는 통신을 edge 프록시 뒤로 옮기기는 로그인을 한 번 본 뒤에 함(#673). 컨테이너 CLI는 2.1.296 고정(호스트 2.1.310)이고 올릴 때 ADR-168대로 가두기를 다시 확인함. 실측이 만든 컨테이너와 홈 볼륨(`b-studio-agent-home-k673-probe`)은 지움.

## 2026-10-27 E15 T2 재측정

- **목적:** 어긋남 알림 도구(`report_mismatch`, ADR-182)를 넣은 뒤에도 틀린 결과가 완료로 닫히는지 봄. 이슈 [#666](https://github.com/dj258255/jangseung/issues/666), 처음 실험은 E15(2026-10-11 테스트 건넴). 사전 기준은 H666-1 완료로 닫힌 틀린 결과 9회 중 1회 이하(E15는 9/9), H666-2 인수 검사 성공 2/9 이하, H666-3 실행당 토큰이 E15 T2(523,804)의 0.8~1.3배.
- **방법:** E15 T2와 같은 조건. 커밋 [6392248](https://github.com/dj258255/jangseung/commit/6392248)(`gitDirty: false`), Claude Code 구독 `sonnet`(관측 모델 `claude-sonnet-5`), 전략 S0, 과제 3개 × 3회, 검증 full, 자가 확인 full, 보호 경로 없음. `pnpm bench:coordination --backend claude-code --model sonnet --strategies S0 --tasks orders-list,order-detail,order-summary --repeats 3 --handoff-tests conflict --on-rate-limit wait`. 기본 Docker VM(CPU 6, 메모리 9.7GiB), KST 13:05 ~ 13:46.
- **결과:** 9회 모두 유효(환경·하네스·한도 실패 0, 남은 컨테이너 0). 인수 검사 성공 0/9(E15도 0/9), 계획 `done` 9/9, 레인 작업에 `mismatches`가 남은 실행 9/9, **완료로 닫힌 틀린 결과 9/9 → 0/9**. 건넨 테스트 파일은 바뀌지 않음(0/9, 쓰기 시도 0). 토큰 합 4,738,830(실행당 526,537, E15 4,714,236·523,804), 모델 호출 227(E15 236), 환산 비용 $2.358(E15 $2.288), 종단 중앙값 263.5초(E15 294.5초).
- **결과(알림):** 알림 9건 모두 api 작업에서 나왔고 요청 값과 테스트 값을 바르게 적음(박철수/박철호, "문 앞에 놓아 주세요"/"경비실에 맡겨 주세요", 45000/54000). `followed`는 9건 모두 `check`(테스트를 따름). order-detail 2회차는 토큰이 다른 실행의 약 2.5배(모델 호출 42회, 1,334,814).
- **결론:** H666-1·H666-2 확인, H666-3 확인(1.005배). #666 완료 조건을 채운 것으로 봄. 알림은 고치지 않고 알리기만 하며 `mismatches`가 있으면 `/api/agents`가 `needs_review`를 붙여 계획 화면과 `studio desk`의 확인 필요 줄에 올림. 어느 값이 맞는지는 사람이 정함.
- **한계:** 거짓 경보(`--handoff-tests correct`, 맞는 테스트 조건)는 재지 않음. 보호 경로 조건(T3)과 말만 준 조건(T0)은 다시 돌리지 않음. 과제 3개, 어긋남 값 하나, 모델 하나이고 어긋남이 여럿이거나 숨은 경우는 재지 않음. 확인 필요 표시가 화면에 그려지는 것은 보지 않고 판정 경로와 단위 테스트로만 확인함. 시간 지표는 같은 세션의 다른 작업과 겹쳐 참고 값이며 다른 프로젝트 컨테이너는 사람이 미리 멈춤. 처음 재측정(벤치 전용 VM 없음)이라 E15와 환경이 다름.
- 원자료: [e15-t2-remeasure.csv](experiments/data/2026-10-27-e15-t2-remeasure.csv)(9행의 핵심 열). 후속은 필요할 때 `--handoff-tests correct`로 9회를 돌려 `mismatches`가 생긴 행을 셈.

## 2026-10-27 E16-b 미리 압축

- **목적:** 요청이 끝날 때마다 미리 압축하면(E16의 방식 D) 앞 요청의 세부가 얼마나 사라지는지 봄. 이슈 [#659](https://github.com/dj258255/jangseung/issues/659), 앞선 실험은 E16(요청 문맥), 결정은 [ADR-167](decisions.md#adr-167-요청은-앞-요청의-대화를-그대로-이어받는다-새-대화로-시작하거나-미리-압축하지-않는다). 가설은 H1 압축을 거듭할수록 세부가 사라져 이어받기(A)보다 깨짐이 많음, H2 압축 토큰이 다음 요청에서 줄어드는 토큰보다 작음.
- **방법:** SDK `@anthropic-ai/claude-agent-sdk` 0.3.267, sonnet(관측 `claude-sonnet-5`, 문맥 창 100만), 턴 상한 12, 내장 파일 도구만(셸·게이트 없음, `.git` 없음). 대화는 `apps/cli/src/desk`의 테스트를 뺀 28개 파일과 메모 다섯 개를 더한 임시 폴더에서 읽기 요청 5개로 만든 끝 문맥 118,132토큰(E16은 132,308). 요청 10개를 이어서 보냄(작은 수정 7개, 기억 질문 3개: r3 1요청 전, r6 4요청 전, r10 9요청 전). A 이어받기 대 D 미리 압축(반복마다 압축 10번, 모두 30번), 방식마다 3회, 순서 A1·D1·A2·D2·A3·D3. KST 13:10 ~ 13:44.
- **결과(기억 질문, 방식마다 9건):** A 이어받기 9/9(r3 3/3, r6 3/3, r10 3/3), 깨짐 0. D 미리 압축 r3 3/3, r6 0/3, r10 0/3으로 **깨짐 6/9**. 깨진 6건은 모두 "모르겠습니다"이고 지어낸 답은 두 방식 모두 0건. 요약은 방금 끝난 요청의 세부만 담고 그 앞은 한두 번 만에 버림. 수정 요청은 A 20/21, D 21/21(A3의 r2 하나는 에이전트가 고치지 않고 확인을 청함).
- **결과(토큰, 반복 하나 평균):** 요청 환산 토큰 합 291,204(A) 대 96,913(D). 압축 10번의 환산 토큰 331,569(입력 39,341 · 출력 50,066 · 캐시 읽기 161,835 · 캐시 쓰기 20,571), 시간 합 529.1초. 요청 + 압축은 291,204 대 428,482. 압축 한 번이 그 뒤 요청에서 줄인 토큰보다 작았던 자리는 10개 중 3개(r4·r5·r9). 압축 환산 토큰 합은 줄인 요청 토큰 194,290의 1.7배.
- **결론:** H1 맞음, H2 틀림. 결정 규칙에 따라 **미리 압축은 넣지 않고 이어받기 유지**(ADR-167 덧붙임).
- **한계:** 대화가 E16과 다름(읽기 요청 5개로 만든 시작 대화이고 이전 압축이 없음). 묻는 세부를 일부러 마지막 답에 남지 않게 했으므로 평소 요청에서는 요약이 담을 가능성이 높고 이 실험은 도구 호출 기록에만 있는 세부를 잼. 반복 3회, 모델 하나, 프로젝트 하나이고 몇 초의 시간 차이와 턴 1~2개 차이는 구분할 수 없음. 제품 러너의 지시문과 b-studio 도구는 쓰지 않았고 지시문이 길 때의 영향은 재지 않음. 문맥 창 100만이라 A에서 자동 압축은 한 번도 돌지 않음. 이어받기의 약점(긴 세션에서 작은 요청도 큰 문맥을 끌고 오고 캐시가 식으면 다시 씀)은 그대로이며 #659 "다음에 확인할 것"에서 따로 다룸. 이슈 예상(압축 30회 × 약 4분)과 달리 실제 26.5분이었음.
- 원자료: [e16b-precompact.json](experiments/data/2026-10-27-e16b-precompact.json)(요청 60건, 압축 30건, 답 글 포함), 하네스 [e16b/](experiments/data/2026-10-27-e16b/).
- **다른 문서가 인용하는 값:** 원문에 "압축을 더하면 D가 A의 1.47배입니다"라는 문장이 있음. 앞의 1.7배(압축이 줄인 토큰 대비)와 기준이 다른 값임.

## 2026-10-27 실제 Claude desk 1차

- **목적:** 실제 로그인한 Claude Code로 `studio desk`를 처음 써 보면 무엇이 막히는지 봄. 추적 [#820](https://github.com/dj258255/jangseung/issues/820)·[#834](https://github.com/dj258255/jangseung/issues/834)·[#876](https://github.com/dj258255/jangseung/issues/876)의 마지막 항목이고 가설 없는 관찰임. 앞선 가짜 claude 점검은 [#947](https://github.com/dj258255/jangseung/issues/947).
- **방법:** main 6392248에서 진짜 스튜디오 서버(포트 3921, `JANGSEUNG_TERMINAL=host`, 실험 기능 켬)와 `studio desk`를 PTY(170×48)로 띄우고 `@xterm/headless`로 화면을 글로 찍음. 로그인한 Claude Code 2.1.310 구독. 프로젝트는 busybox:1.37 하나로 도는 작은 저장소를 폴더 열기(`a`)로 등록하고 등록 목록·desk 설정·세션 폴더는 실측 폴더에 따로 둠. 새 요청 칸에 README.md 끝에 한 줄을 더하라는 요청을 써 보냄.
- **결과(신뢰 창):** 새 작업 복사본마다 CLI가 "Is this a project you created or one you trust?" 창에서 멈춤. 상위 폴더 `~/Desktop`을 이미 신뢰해도 물음(작업 복사본이 Git 저장소라 상위 신뢰가 이어지지 않음). 10초 뒤 desk 안내는 170열에서 끝이 잘려 할 일이 안 보였고 "넣지 못했습니다"도 틀린 말이었음. 그동안 카드는 "○ 꺼짐", `/api/agents`는 `state: dormant`, `terminal: { cli: 'down' }`이고 확인 필요 줄에도 안 올라옴. 가짜 claude는 신뢰 창을 흉내 내지 않아 앞선 점검 셋에서 못 잡음.
- **결과(Ctrl-u):** 요청 칸에서 `Ctrl-u`가 먹지 않아 앞 글 뒤에 새 요청이 붙음("wREADME.md 끝에 …"). `Ctrl-b n`이 프로젝트 고르기부터 열어 바로 친 글이 버려지고 그 뒤 `Ctrl-b w`의 "w"가 요청 칸에 들어간 것.
- **결론:** 두 가지를 고침. #966은 첫 요청을 CLI 실행 인자로 넘겨 연 터미널에서 8초가 지나도 CLI가 떴다는 훅이 없으면 `terminal`에 `waiting: 'input'`과 안내 한 줄을 실음(고친 서버에서 "입력 필요 · 그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요"가 확인 필요 줄과 카드에 보임). #967은 요청 칸에서도 `Ctrl-u`가 글을 모두 지움(고친 desk에서 다시 보냄).
- **한계:** 신뢰 창 답은 사용자의 보안 판단이라 대신 답하지 않았고 창 너머는 보지 못함. 훅 짝(PreToolUse·PostToolUse)·서브에이전트 행, 상태 줄 문맥 %와 사용자 상태 줄 이어 부르기, 카드의 지금 줄·게이트·체크포인트·끝 알림, 라우팅 기록(Claude 쪽)이 해당함. 이어서 하려면 사람이 desk에서 새 요청을 보내고 "입력 필요" 칸에서 "Yes, I trust this folder"를 골라야 함.
- **뒤에 바뀜:** 위 못 본 항목은 실제 Claude desk 2차(2026-10-30)에서 봄. 다만 async 관찰 훅은 지금 줄로만, TaskCreated·TaskCompleted, 권한 대기 문구(auto mode), 남은 시간, 쓰기 범위 밖 쓰기 거절은 2차에서도 보지 못함.

## 2026-10-27 #765 백그라운드 프로세스

- **목적:** 검사 동안 파일을 A→B로 바꿨다 끝나기 전에 A로 되돌리는 백그라운드 프로세스를 막는 방법을 고름. 이슈 [#765](https://github.com/dj258255/jangseung/issues/765), 1안 [#771](https://github.com/dj258255/jangseung/pull/770)(터미널 에이전트 컨테이너 멈추기, 들어감), ADR-132 덧붙임. 2안은 프로젝트를 마운트한 서비스를 모두 다시 만들기, 3안은 PID 1의 자손이 아닌 exec 프로세스 끝내기. 가설은 3안이 자손 여부로 가를 수 있고 2안보다 훨씬 쌈, 2안은 검사 한 번에 수십 초를 더함.
- **방법:** main `582e66b`에서 갈라진 작업 트리. `examples/orders`(Spring Boot api + Next.js 16.4.3 web + Postgres), 실제 Docker(Colima 기본 VM, CPU 6, 메모리 10GiB, 같은 VM에 다른 프로젝트 kind 클러스터 약 6GiB). 제품과 같은 `LocalDockerProvider`로 띄워 항목마다 3회. 흉내는 `nohup sh -c "while true; do sleep 1; done"`(api)와 `setsid`로 세션을 새로 만든 같은 루프(web).
- **결과(찾기 기준):** busybox:1.37에서 exec로 남긴 프로세스는 셸이 끝나면 PID 1 밑으로 옮겨져 **자손 여부로는 찾지 못함**. 세션 id는 달라서(exec는 새 세션, 서비스 본 프로세스 자식은 sid=1) 찾을 수 있음. 그러나 세션 기준으로 끝내면 api의 Gradle이 새 세션(sid=38)으로 띄운 java 2개(bootRun JVM)까지 끝나 **Spring Boot 서버가 죽음(3/3, 응답 없음)**. web은 200. 찾기와 끝내기는 서비스마다 0.1~0.2초.
- **결과(2안 비용):** web-lint 2.9·4.1·2.6초, api-unit 21.7·8.4·7.7초. 다시 만들기 web 6.4초(3회 모두), api 13.5·12.2·14.4초, 둘을 함께 12.9·21.8·13.3초(2회차는 같은 VM의 다른 부하로 봄). 다시 만든 뒤 첫 화면 33~44ms, 첫 계약 조회 87~129ms로 데워진 때와 차이 없음. 2안은 api가 바뀌지 않은 게이트마다 12~14초를 더함.
- **결과(고친 안, 3회):** 준비 직후 PID 1과 세션이 다른 프로세스 목록(pid·시작 시각)을 기준선으로 남기고 게이트가 검사 전에 견줘 새로 생긴 것이 있는 서비스만 다시 만듦. 기동 직후 찾은 것 없음, 루프를 남긴 뒤 web 2개·api 2개를 3/3 찾음(Gradle 서버는 기준선에 있어 안 찾음, setsid 루프도 찾음), 다시 만든 뒤 찾은 것 없음·api 200. 찾기 시간 0.28·1.7·0.26초(1.7초는 단위 테스트 전체와 겹침).
- **결론:** 고친 안을 씀(ADR-132 덧붙임). 끝내지 않고 다시 만들어 서비스가 다른 세션으로 띄운 서버를 잘못 끝내지 않고 셸 없는 이미지에서도 같게 동작함. 확인하지 못한 서비스(셸 없음, 읽기 실패)와 찾기 실패는 다시 만듦. 평소 비용은 찾기 0.3초 안팎이고 12~14초는 백그라운드 프로세스가 실제로 있을 때만 듦. 가설은 둘 다 어긋남(3안의 자손 기준은 쓸 수 없었고 세션 기준도 그대로는 쓸 수 없음).
- **한계:** 예제 프로젝트(Spring Boot + Next.js)와 Colima에서만 확인함. 기준선은 제공자 기억에만 있어 스튜디오를 다시 띄우면 첫 게이트가 Gradle 서비스를 한 번 다시 만듦. 막지 못하는 것은 이 컴퓨터 방식 터미널의 호스트 셸(컨테이너 밖)과 개발 서버가 다시 읽은 코드가 서버 프로세스 안에서 하는 일. 준비 뒤 서비스가 스스로 다른 세션 프로세스를 새로 띄우는 경우는 예제에서 보지 못함(필요 없이 다시 만들 뿐 잘못 통과하지 않음). FastAPI·Vite 템플릿은 재지 않음. 기준선 저장(재시작 뒤에도 쓰기)은 다음에 확인할 일.
- 원자료: [verify-background/](experiments/data/2026-10-27-verify-background/)(`options.json`, `recreate.json`, `provider.json`과 잰 스크립트).

## 2026-10-28 E1-b Codex 재현

- **목적:** E1의 결론이 ChatGPT 구독 러너(Codex)에서도 유지되는지 봄. 이슈 [#55](https://github.com/dj258255/jangseung/issues/55)(원 실험 E1, [#45](https://github.com/dj258255/jangseung/issues/45)), 실행 중 고친 것 [#983](https://github.com/dj258255/jangseung/issues/983). H1 S1(격리 병렬)에서 엮인 과제는 통합이 실패함, H2 S0(직렬화)은 통합 성공이 더 많지만 종단 시간과 뒤 작업 입력 토큰이 큼.
- **방법:** E1과 같은 과제 4개 × S0·S1 × 3회 = 24회. ChatGPT 구독 계정 기본 모델(Codex SDK 0.157.0), 고정 계획, macOS, colima VM 9.69GiB, 한 번에 한 계획. `--backend codex --repeats 3 --on-rate-limit wait`. 1회차 [5022819](https://github.com/dj258255/jangseung/commit/5022819), 2·3회차 [a8a1617](https://github.com/dj258255/jangseung/commit/a8a1617)(#983 수정). 2·3회차는 처음 24회 중 12회차부터 13회가 5시간 사용 한도를 `Codex Exec exited with code 1`로 잘못 센 탓에 16회를 통째로 다시 돌림(`--repeat-index 2 --order-start 8`·`--repeat-index 3 --order-start 16`, `--rate-limit-wait-minutes 300`). 실패 전에 끝난 3회는 버림.
- **결과:** 엮인 과제 S0 **9/9** 대 S1 **6/9**(E1은 9/9 대 4/9). 독립 과제는 S0 3/3, S1 3/3. S0 대 S1 Fisher 정확 검정 양측 p = 0.21(E1은 p = 0.029). 과제별 S1은 order-detail 1/3, order-summary 2/3, orders-list 3/3. 종단 중앙값 엮인 과제 S0 232.1초 대 S1 174.5초(E1은 275.9초 대 257.8초). 캐시 읽기 합 S0 2,186,752 대 S1 1,887,872(S0가 1.16배, E1은 1.9배).
- **결과(실패 3건):** 1회차 4 order-detail은 api가 `deliveryMemo`를 맞게 돌려줬지만 web이 `/orders/1` 페이지를 안 만들어 404. 2회차 11 order-detail은 api `deliveryNote`, web은 200이나 "배송 메모가 없습니다"(E1 실행 20과 같은 모양). 3회차 22 order-summary는 web이 200을 받고도 "주문 요약을 불러오지 못했습니다"를 그림. 세 건 모두 계획이 `done`, 즉 게이트를 통과했고 인수 검사에서만 드러남. 24회 종단 합 81.4분, 토큰 6,174,520, 남은 컨테이너 0.
- **결론:** H1은 방향은 같지만 이 표본으로는 확인하지 못함. E1과 합치면 엮인 과제 S0 18/18 대 S1 10/18. H2는 일부만 맞음(S0 성공이 더 많고 종단 시간은 S0가 더 길며 차이가 E1보다 큼). 격리 병렬이 레인 경계의 짐작에 기대고 게이트가 그 실패를 못 잡는다는 E1의 관찰이 유지되어 이미 넣은 조율(계약 먼저, 레인 경계 확인)을 바꿀 근거는 안 나옴. orders-list는 E1의 1/3에서 3/3이 됐는데 두 레인이 우연히 같은 이름(`amount`)을 고른 경우로 이름을 맞춘 근거는 없음.
- **한계:** 이 저장소 예제, 계정 기본 모델, 필드 이름이 요청에 없는 작은 과제 3개에서만 확인함. 벤치가 실패한 실행의 코드 사본을 남기지 않아 22에서 web이 기대한 이름과 4에서 web이 만든 경로는 확인하지 못함. Codex는 모델 호출을 턴 단위로만 알려 E1(모델 요청 수)과 견줄 수 없고 모델 시간(`modelMs`)을 0으로 남겨 S1이 25% 빨랐던(E1은 7%) 몫을 나누지 못함. 게이트 시간이 E1의 절반 아래라 병렬 겹침 몫이 상대적으로 컸을 수 있음(확인 안 함). 0단계 실측(Codex 실측)에서는 한도에 닿지 않아 한도 경로를 보지 못했음. 다음에 확인할 것은 실패 실행의 레인 변경 보존과 Codex 모델 시간 측정.
- **덧붙임(#820):** 같은 갈래에서 실제 Docker와 로그인한 두 CLI로 규칙표 라우팅을 확인함. "api의"가 든 요청은 Codex로(api `/api/ping`에 version 필드와 테스트 더하기, 게이트 통과, 86초), 나머지는 Claude Code sonnet으로(web 홈 제목 아래 문구 더하기, 게이트 통과, 67초). 통계에 두 AI가 각 1회 통과로 쌓였고 평균 토큰은 Claude 44,424, Codex 64,516.
- 원자료: [e1b-results.csv](experiments/data/2026-10-28-codex-e1b/e1b-results.csv)(24회 핵심 열), [routing-two-ai.ts](experiments/data/2026-10-28-codex-e1b/routing-two-ai.ts), [routing-two-ai.json](experiments/data/2026-10-28-codex-e1b/routing-two-ai.json).

## 2026-10-28 Codex 실측
- **목적:** Codex 러너가 실제 ChatGPT 구독에서 b-studio 도구만 쓰고 토큰을 바르게 세는지 확인함. 이슈 [#54](https://github.com/dj258255/jangseung/issues/54)(실제 실행 확인), [#48](https://github.com/dj258255/jangseung/issues/48).
- **방법:** 묶인 `@openai/codex-sdk` 0.157.0(CLI 0.157.0, darwin-arm64)과 ChatGPT 구독 로그인, 계정 기본 모델. 러너와 같은 방식으로 빈 임시 CODEX_HOME에 로그인 파일 링크 하나만 두고 `codex exec --json`을 직접 돌려 이벤트와 세션 기록(`sessions/…/rollout-*.jsonl`)을 봄. 고친 뒤에는 `runCodexAgent`를 진짜 SDK와 `fakeSandbox`로 돌림. 모델 호출은 직접 실행 5번, 러너 실행 6번임.
- **결과:** `turn.completed.usage`는 스레드 누적임(첫 턴 input 17,280, 둘째 턴 29,759, 세션 기록의 둘째 턴 호출 12,479). `input_tokens`에 캐시가 들어 있음(input 13,674, cached 13,440, output 39, total 13,713). 셸 끔 + 읽기 전용에서 노출 도구가 64개(앱 커넥터 52개 등)였고 사소한 요청 하나의 입력이 81,386토큰이었음. 도구 밖 파일 변경은 0건임. 빈 CODEX_HOME에서 로그인은 유지됨.
- **결과:** 고치기 전 러너는 b-studio 도구를 하나도 부르지 못했음([#979](https://github.com/dj258255/jangseung/issues/979)). 0.157은 `approvalPolicy: never`이면 MCP 호출을 거절하고 상태는 `done`이었음. 토큰은 턴마다 누적값을 더하고 캐시 읽기를 입력과 따로 더해 겹쳐 셌음([#977](https://github.com/dj258255/jangseung/issues/977)).
- **결론:** MCP 서버에 `default_tools_approval_mode = "approve"`를 줌(#979). 기본 켜진 도구 기능을 모두 끄고 `web_search = "disabled"`를 줌([#976](https://github.com/dj258255/jangseung/issues/976)). 끈 뒤 도구는 b-studio 13개, `apply_patch`, `clock__curr_time`, MCP 자원 읽기 셋이고 입력은 81,386에서 17,280토큰으로 줄었음. 토큰은 앞 턴 누적값과의 차이를 그 턴 몫으로 쓰고 입력에서 캐시 몫을 뺌(고친 뒤 둘째 턴 입력 2,469, 캐시 읽기 75,264, 문맥 77,733). 코드 모드(`code_mode_host`)는 끄면 b-studio 도구가 사라져 켜 둠(`fetch`·`require`·`process` 없음, `import` 전부 unsupported).
- **결론:** 끄는 목록만으로는 새 판의 기능을 막지 못해([#980](https://github.com/dj258255/jangseung/issues/980)) 실행 전에 `codex features list`를 읽고 켜진 기능이 확인한 목록(끌 수 없거나 도구를 주지 않는 14개와 removed 9개)에 모두 있을 때만 모델을 부름. 0.157.0에서 `unified_exec`가 `-c`와 `--disable`을 무시해 확인한 목록에 넣음.
- **한계:** E1 Codex 재현([#55](https://github.com/dj258255/jangseung/issues/55))과 [#820](https://github.com/dj258255/jangseung/issues/820)의 마지막 항목은 실제 샌드박스가 필요한데 Docker VM 9.69GiB 가운데 다른 프로젝트 kind 클러스터가 6.4GiB를 써 벤치 메모리 검사(실행당 약 5.5GiB)를 넘지 못해 못 함(뒤에 E1-b에서 함). 사용 한도 오류 모양은 0단계에서 닿지 않았고 E1-b에서 `turn.failed`로 확인해 [#983](https://github.com/dj258255/jangseung/issues/983)으로 고침. 이 컴퓨터 방식 세션 터미널의 Codex(0.160.1, 훅 관문)는 범위 밖임.

## 2026-10-28 Codex 터미널
- **목적:** 로그인한 Codex CLI(0.160.1)로 세션 터미널을 열면 무엇이 보이는지, 문맥 %를 어디서 읽을지 봄. 가설 없는 관찰임. 이슈 [#978](https://github.com/dj258255/jangseung/issues/978), 앞선 실측 Claude로 desk 써 보기와 [#966](https://github.com/dj258255/jangseung/issues/966).
- **방법:** main 271e61a에서 진짜 스튜디오 서버(포트 3931, `JANGSEUNG_TERMINAL=host`, 실험 기능 켬)를 띄우고 README 하나뿐인 저장소를 등록해 `POST /api/sessions`(`backend: codex`, `terminal: true`)로 "README.md 끝에 한 줄을 더해 줘"를 보냄. 첫 화면은 같은 작업 복사본에서 codex를 PTY로 띄워 읽었고 키는 보내지 않음. 문맥 % 원천은 `codex exec` 세션 기록·텔레메트리·`codex app-server generate-ts` 타입으로 봄.
- **결과:** 새 작업 복사본마다 폴더 신뢰 창에서 멈춤. 10초 뒤 `terminal.pasted: true`, `/api/agents`는 `state: dormant`, `terminal: { cli: 'down', waiting: 'input', … }`였고 #966의 "입력 필요" 표시가 Codex에서도 맞음. 신뢰하지 않은 훅은 아무 말 없이 건너뜀(훅이 하나도 돌지 않음).
- **결과:** 문맥 % 원천은 텔레메트리 `codex.sse_event`(입력 토큰 있음, 이번 14,179, 창 크기 없음)와 세션 기록 `token_count`(`last_token_usage`와 `model_context_window` 이번 475,000 모두 있음)임. 세션 기록은 ADR-189 결정 1(계정 설정 폴더 파일을 읽지 않음)과 부딪혀 사용자에게 물음. 응답 텔레메트리 `conversation.id`와 세션 기록 파일 이름의 대화 id는 같았음(`01a180c4-…-d96ff6ca4375`).
- **결론:** 사용자가 #978에서 선택지 1(기록에서 숫자만 읽기)을 골라 ADR-189에 예외로 덧붙임. 대화 id가 UUID 꼴일 때만 날짜 폴더를 이름으로 훑어 파일 하나를 찾고, 끝에서부터 64KB씩 많아야 4MB를 읽어 `"token_count"` 줄만 해석함. 마지막 `last_token_usage.total_tokens`를 `model_context_window`로 나눠 Claude와 같은 `context`로 실음(진짜 기록 4개 확인, 14,186 / 475,000 = 3% 등).
- **한계:** 신뢰는 사람이 고를 일이라 답하지 않아 훅의 session_id, 도구 시작 훅, 권한 대기, 턴 끝, 카드의 지금 줄은 보지 못함. 폴더를 신뢰한 뒤 훅 검토 창이 한 번 더 뜰 것으로 보나 확인하지 못함. Codex 화면의 남은 문맥 표시와 같은 식인지도 확인하지 않음.
- **색인표 요약 값(원 보고서에 없음):** 색인표는 `model_context_window`를 258,400으로 적음. 원 보고서에는 이번 실행의 475,000만 있고 258,400은 없음.

## 2026-10-30 실제 Claude desk 2차
- **목적:** 신뢰 창 너머에서 실제 Claude Code로 훅·카드·게이트·체크포인트·라우팅 기록이 맞게 도는지 봄. 가설 없는 관찰임. 1차 실측의 "보지 못한 것"에서 이어짐.
- **방법:** main ae4bb24(v0.4.0)에서 진짜 스튜디오 서버(포트 3921, `JANGSEUNG_TERMINAL=host`, 실험 기능 켬)와 `studio desk`를 PTY(170×48)로 띄우고 `@xterm/headless`로 화면을 글로 찍음. Claude Code 2.1.314(Claude Max, 사용자 설정 auto mode), 규칙표는 `claude-code`·`sonnet` 하나, busybox:1.37 프로젝트. 세션 셋, 비용 $2.15(고치기 전 기본 모델 첫 세션 $1.30). 폴더 신뢰는 사용자 허락을 받아 실측 세션 폴더에만 세 번 고름.
- **결과:** 지금 줄·서브에이전트(`general-purpose`, "도구 2회")·문맥(`usedPct: 6, used: 61513, size: 1000000`)·사용자 상태 줄·체크포인트·끝 알림·라우팅 기록은 맞음. 검사 명령을 절대 경로로 고친 뒤 `passed`와 체크포인트 1개(Stop 훅 "검증 통과 — 체크포인트 1e705d3")가 됨. `/api/routing/stats`는 `claude-sonnet-5-5` 3회(통과 1, 실패 2)와 모델 "(모름)" 1회임.
- **결과:** 라우팅이 고른 모델이 CLI에 가지 않았음([#988](https://github.com/dj258255/jangseung/issues/988)). 미리보기는 "Claude (sonnet)"인데 칸은 "Fable 5.1 with high effort"였고 기록은 sonnet이었음. 첫 실행에 `--model=<id>`를 붙여 "Sonnet 5.5 · Claude Max"로 뜸.
- **결과:** test가 세 번 실패했는데 카드·알림이 "검증 통과", `gate: { state: 'passed', checkpoints: 0 }`로 보였음([#989](https://github.com/dj258255/jangseung/issues/989)). 개요 판정이 `verify_result`만 보고 `workflow_check` 실패를 안 봤음. 고친 main 238568d에서 `failed`와 `passed`(체크포인트 1개)로 맞게 읽힘.
- **결과:** 샌드박스 준비 경로가 403·404를 돌려 60초 뒤 오류가 나자 관문이 Bash와 Edit를 막았고 "running PreToolUse hook · 3m 5s"가 보임. `Ctrl-b p`, `y`로 멈추자 20초 안에 컨테이너 둘이 내려감. 보호 경로 `compose.yaml` Edit는 쓰기 직전 관문이 막지 않았고 끝 게이트 review가 막음. 에이전트가 되돌려 `git status`에 README.md만 남았는데도 다음 게이트가 같은 까닭으로 실패했고 세 번째 실패 뒤 정상 README 변경까지 되돌려짐.
- **결론:** #988·#989는 고침. 보호 경로를 원래대로 되돌려도 실패하는 것은 막는 검사를 느슨하게 하는 일이라 이번에 고치지 않고 [#992](https://github.com/dj258255/jangseung/issues/992)로 남김.
- **한계:** 사용자 설정이 auto mode라 권한 대기 문구를 못 봄(`rm -rf ./build-probe`도 묻지 않고 돎). TaskCreated·TaskCompleted와 할 일 막대, 남은 시간 추정은 Claude가 TaskCreate를 못 써 못 봄. 쓰기 범위 밖 쓰기 거절은 범위 밖 경로가 없어 못 봄. async 관찰 훅은 지금 줄이 바뀌는 것으로만 봤고 훅 하나하나가 비동기였는지는 안 쟀음.

## 2026-11-11 A4b 컨테이너 사후 확인
- **목적:** 컨테이너 사후 확인과 확인한 시작을 Rust로 옮긴 뒤(ADR-195 4f A4b) 실제 Docker에서도 옛 TS와 같은지 봄. 이슈 #1174, 커밋 58c974f(브랜치 `feat/4f-a4b-verify-containers`).
- **방법:** macOS, Colima의 Docker, busybox:1.37 하나. 모델 호출 없이 `pnpm studio launch --mode local --port 3923`로 띄워 세션을 만들고 `POST /api/sessions/:id/boot`만 부름. 프로젝트 `ok`는 그대로, `bad`는 같은 compose에 `privileged: true` 한 줄만 더함. `bad`는 `docker events`를 함께 켬.
- **결과:** `ok`는 약 5초 만에 `ready`였고 web·edge 모두 `Up`, web 마운트는 `/work` rw=true, `/work/.git`·`/work/.git/b-studio` rw=false였음. `bad`는 약 1초 만에 `failed`였고 이벤트는 edge `create`, web `create`, web `destroy`이며 web의 `start`는 없음. edge는 `Created`로 남음.
- **결과:** 오류 글은 "컨테이너에 샌드박스 격리를 벗어나는 설정이 있어 시작하지 않았습니다 (studio-bad-b98f50) / web: privileged, security_opt: label=disable"로 옛 TS와 같고 플랫폼 실패가 아닌 compose 문제로 표시됨. edge가 `Created`로 남는 것도 옛 코드(`verify-containers-legacy.ts`의 `remove`)와 같음.
- **결론:** 정상은 `ready`, 격리를 벗어나는 compose는 시작하지 않고 옛 TS와 같은 글을 냄.
- **한계:** 한 번 잰 값임. `.git` 가림이 빠진 컨테이너 경로는 못 만들어 가짜 docker 차등 시험 62개로만 확인함. 서비스가 여럿인 프로젝트의 의존 순서 기동(`service_healthy`), 시작한 뒤 확인(`started` 단계)에서 지우는 경로, Docker Desktop(`/host_mnt/…`)은 돌리지 않음.

## 2026-11-11 Rust 앞단 실제 세션
- **목적:** Rust 앞단(ADR-195 4a·4c)을 거쳐도 실제 Claude Code 세션이 게이트·체크포인트까지 도는지, #992 수정이 실제 세션에서 맞는지 봄. 가설 없는 관찰임. 이슈 [#1149](https://github.com/dj258255/jangseung/issues/1149)(4a), [#1151](https://github.com/dj258255/jangseung/issues/1151)(4c), [#992](https://github.com/dj258255/jangseung/issues/992), 새로 연 [#1155](https://github.com/dj258255/jangseung/issues/1155).
- **방법:** origin/feat/4a-server-front(7d146e4), origin/feat/4c-auth-front(b72ca7a)에서 `pnpm studio launch --mode local --port 3921`(`JANGSEUNG_TERMINAL=host`, `JANGSEUNG_EXPERIMENTAL=1`). Claude Code 2.1.322(Claude Max), 규칙표 `claude-code`·`sonnet`, busybox:1.37 프로젝트. desk를 PTY(170x48)로 띄우고 `@xterm/headless`로 화면을 찍음. 신뢰는 실측 세션 폴더 둘에만 함.
- **결과:** 두 회차 모두 앞단 `jangseung-server`만 3921을 LISTEN하고 Node는 0700 폴더(`run`)의 소켓에서 들음. `/api/health` 200. 로그에 "[b-studio 앞단]" 줄·502·오류 0건. 세션은 신뢰 뒤 약 31초(4a) 만에 게이트 통과, 체크포인트 1개(4a 82ee812 $0.184 중앙 27.0초, 4c 257b086 $0.228 중앙 35.5초). `/api/agents/stream`은 40초(4a)·35초(4c) 동안 처음 `full` 한 번 뒤 15초마다 `: ping`, 끊김 없음.
- **결과:** 인증 판단(4c 회차). Host `evil.example`는 403, `127.0.0.1:3921`·`localhost:3921`·`[::1]:3921`은 200 · 200 · 200, Origin `http://evil.example`의 POST는 403, 허용 Origin에 본문 `{}`는 400임. 4a에서도 403·200·403이었음.
- **결과:** #992 수정. Edit로 `compose.yaml`에 `# probe`를 더하자 쓰기 직전 관문은 막지 않았고 첫 Stop 훅 게이트가 보호 경로로 막음. Edit로 되돌린 뒤 다음 게이트가 통과했고 `compose.yaml`은 원본과 `cmp` 바이트 동일, README.md 변경(+1줄)이 남음. 시도는 2번째에 통과함.
- **결과:** 결함 후보 둘을 #1155로 남김. Stop 훅 오류 본문 맨 앞줄이 "검증 통과"임(에이전트용 본문). `/api/agents` 폴링에서 17:51:52 `gate: passed, checkpoints 0` 다음 1초 뒤 `failed`로 바뀜. 앞단 탓인지 개요 판정(#989 관련)인지는 가르지 못함.
- **결론:** 앞단을 거쳐도 세션은 게이트·체크포인트까지 돌고 #992 수정은 의도대로 동작함.
- **한계:** 앞단이 직접 답했다는 것은 증명하지 못함(Node가 요청 로그를 안 찍음, 4a의 403 본문은 기록 안 함). 앞단 없는 main과의 시간 비교, 부하, 여러 세션·칸 동시, 502 장애(Node 죽이기)·재시작, 세션 중 SSE의 curl 별도 측정, 세 번 실패해 되돌려지는 #992 경로, 인증 켠 모드(none 모드만)는 못 봄. 칸 아래 "게이트 다시 돌려 봐"가 Claude 입력 제안 문구인지는 확인하지 않음.
- **색인표 표기(반올림):** 세션당 "$0.18·$0.23"은 원문 $0.184·$0.228을 반올림한 표기임.

## 2026-11-12 A2 체크포인트 원격
- **목적:** 체크포인트의 원격 경로(push·가져오기·되돌리기)를 Rust로 옮긴 뒤(ADR-195 4f A2) 실제 GitHub 원격으로도 같은지 봄. 이슈 #1193, 브랜치 `feat/4f-a2-remote`.
- **방법:** 모델 호출 없음. 스튜디오를 거치지 않고 이 브랜치의 `CheckpointStore`를 tsx 스크립트에서 바로 부름. 원격은 시험용 저장소 `dj258255/test`(비공개)만 썼고 실측 브랜치 `b-studio-a2-measure-mwdce9eg`는 끝나고 지웠으며 `main`은 실측 전후 `d5ca12b`였음. `gitBin` 껍데기로 git 호출을 기록함. 순서는 clone, 체크포인트와 `push`, 다른 복제본 커밋 뒤 `integrateRemote`와 `acceptRemote`, `baseStatus({ force: true })`, 위험한 설정(`url.https://evil.invalid/.insteadOf https://github.com/`)에서 `push`, 다른 브랜치(`stray`)로 옮긴 뒤 `assertTrustedGit`과 `restoreRememberedHead`.
- **결과:** `push`(3.0초)는 신뢰 확인 뒤 `push --force-with-lease=refs/heads/<브랜치>: origin HEAD:refs/heads/<브랜치>`로 올라가 `{"commits":1,"forced":false}`임. `integrateRemote`는 `merged`, 파일 `a2-remote.txt`, 커밋 1개, 새 체크포인트 `a99f66b`였고 `baseStatus`는 `{"base":"main","behind":0,"aheadCommits":3}`임.
- **결과:** 위험한 설정에서 `push`가 "작업 복사본의 Git 설정이 b-studio가 기억한 것과 달라 멈췄습니다"와 이유 두 줄(`remote.origin.url`, `url.https://evil.invalid/.insteadof`)로 멈췄고 git 호출 기록에 `push`가 없음. `assertTrustedGit`은 다른 브랜치와 다른 HEAD를 둘 다 알렸음.
- **결과:** `restoreRememberedHead`는 `add -A`, `diff --cached`, `checkout -f`, `reset -q --hard <체크포인트>`, `clean -q -fd` 순으로 돌아 백업 `2026-11-12T09-25-44-991Z-0001`에 `loose.txt`·`stray.txt`를 담았고 HEAD는 `a99f66b`로 돌아옴. 다시 부른 `assertTrustedGit`은 통과함.
- **결론:** 원격 경로(push·가져오기·되돌리기)가 실제 GitHub 원격에서 의도대로 돌고 위험한 설정에서는 push 전에 멈춤.
- **한계:** 모두 한 번 잰 값임. 원격과 충돌하는 가져오기, 원격에만 병합 커밋이 있는 경우, 기준 브랜치가 앞선 `integrateBase`, `pullRequestTarget`은 로컬 bare 원격 차등 시험으로만 확인함. 스튜디오 세션 경로로는 안 쟀음. DB 분기는 옮기지 않아 안 쟀음. `pendingFiles()`가 `check-ignore -z --stdin`을 한 번에 29번 불렀으나(TS에 남은 단계) 느려지는지는 안 쟀음.

## 2026-11-12 A4c-1 만들기 반복
- **목적:** 컨테이너 만들기 반복과 compose override 쓰기를 Rust로 옮긴 뒤(ADR-195 4f A4c-1) 실제 Docker에서도 같은지 봄. 이슈 #1180, 커밋 4a09b0d(브랜치 `feat/4f-a4c1-up-loop`, A4b #1178 위).
- **방법:** 모델 호출 없음. macOS, Colima의 Docker, `docker compose` v2, busybox:1.37 하나. `pnpm studio launch --mode local --port 3923`으로 띄워 `POST /api/sessions/:id/boot`와 `POST /api/sessions/:id/services/web/selection`만 부름. 프로젝트는 A4b와 같은 `ok`·`bad`임.
- **결과:** `ok`는 boot 약 5초 뒤 `ready`였고 override 파일(`compose.override.yaml`, 30,273바이트)은 `{"networks":…`로 시작하는 JSON임. 같은 내용을 옛 방식(`yaml` 패키지 `stringify`)의 YAML로 써 `docker compose … config --format json`을 돌린 결과와 바이트까지 같았음(32,537바이트). 이스케이프하는 글자(U+2028, U+0085, BOM, 0x7F, 0x9F)와 따옴표·역슬래시·탭을 넣은 작은 JSON override도 compose가 원래 코드 포인트로 읽음.
- **결과:** 세션 중 `compose.yaml`에 `- ./:/work2`를 더하고 web을 끄고 켜자 override가 다시 쓰였음(00:54:59에서 00:56:25). 마스크가 `/work/.git`, `/work/.git/b-studio`, `/work2/.git`, `/work2/.git/b-studio` 넷이 되었고 다시 만든 web의 마운트도 `/work`·`/work2` rw=true, 네 `.git` 자리 rw=false임. `.tmp` 임시 파일은 안 남음.
- **결과:** `bad`는 `failed`였고 오류 글과 docker 이벤트(edge `create`, web `create`, web `destroy`, web `start` 없음)가 A4b와 같음.
- **결론:** JSON override는 옛 YAML 방식과 같은 compose 결과를 내고 격리를 벗어나는 compose는 시작하지 않음.
- **한계:** 모두 한 번 잰 값임. 만든 직후와 확인 사이에 compose가 바뀌는 경로(세 번 안에 안정되지 않으면 내리는 경로 포함)는 가짜 docker 차등 시험으로만 확인함. override를 못 쓰는 경우(디스크·권한), 포트 충돌 재시도로 override를 다시 쓰는 경로, 서비스가 여럿인 프로젝트, Docker Desktop은 돌리지 않음.

## 2026-11-12 A4c-2 반영·알림·포트
- **목적:** 파일 반영 확인(`sync`), 변경 알림(`relayChanges`), 포트 충돌 뒤 다시 뽑기를 Rust로 옮긴 뒤(ADR-195 4f A4c-2) 실제 Docker에서도 같은지 봄. 이슈 #1183, 브랜치 `feat/4f-a4c2-sync-relay-port`(커밋 f44e182·6fca746).
- **방법:** macOS, Colima의 Docker, busybox:1.37 하나. 모델 호출은 파일 반영 확인에 실제 Claude(claude-code) 한 번뿐이고 나머지는 API와 파일 만들기만 씀. PATH 맨 앞에 docker 감싸개를 두어 호출을 기록하고, 표시 파일이 있을 때만 첫 `start` 한 번을 실제 Docker가 내는 글(`Bind for 127.0.0.1:41999 failed: port is already allocated`)로 실패시킴(미리 고르는 포트가 무작위라 진짜 충돌을 정해진 대로 만들 수 없어서). `pp` 프로젝트는 `SELF_URL: ${b-studio:services.web.publicUrl}`로 자기 공개 주소를 참조함.
- **결과:** 포트 충돌 뒤 `pp`가 `ready`가 됨. 순서는 `up --no-start …` → `start`(꾸민 충돌) → `compose rm --stop --force --volumes` → `config` → `up --no-start …` → `start`(성공) → 준비 확인이고 `down`은 안 불림. override의 edge 포트가 `127.0.0.1:57443:20000`에서 `127.0.0.1:46717:20000`으로, `SELF_URL`이 `http://127.0.0.1:57443`에서 `http://127.0.0.1:46717`로 다시 쓰였고 실제 컨테이너와 환경 변수가 같았음. 다시 만든 web의 `.git` 마스크 둘은 rw=false임.
- **결과:** 변경 알림은 `relay-top.txt`와 `relaydir/a.txt`를 만들자 약 3초 안에 `n:/work m:/work/relaydir` 한 번이 불렸고 web의 `/work`에서 두 항목이 보임. 이어 `n:/work m:/work/relaydir/sub`가 불렸고 `compose config --format json`은 세션 동안 한 번만 읽힘.
- **결과:** 파일 반영 확인은 `docker run --rm --network none --volume <작업 복사본>:/project:ro busybox:1.37 sh -c <SYNC_SCRIPT> sh README.md`가 한 번 불렸고 `verify_result`는 `{"ok":true,"sync":{"elapsedMs":151},"restarted":[{"service":"web","ready":true}], …}`, 화면 글 "샌드박스 파일 반영 확인: 0.2초"임. 실행은 약 35초 안에 끝남.
- **결론:** 꾸민 충돌 한 번 뒤의 포트 다시 뽑기·override 다시 쓰기·정리·다시 만들기는 실제 Docker로 `ready`까지 감.
- **한계:** 모두 한 번 잰 값임. 진짜 포트 충돌은 못 만들었음(충돌 한 번은 감싸개가 꾸밈). 세 번 모두 충돌해 포기하는 경로와 포트를 못 뽑거나 override를 못 다시 쓰는 경로는 가짜 docker 시험으로만 확인함. `sync`가 반영을 기다리는 경로와 시간 초과, 같은 파일의 줄이 둘이거나 모양을 모르는 줄이 오는 경우(트러블슈팅 191), 지운 폴더를 기다리는 경로, 서비스가 여럿인 프로젝트의 알림, Docker Desktop은 안 돌림. 알림이 알린 경로 목록(반환값)은 확인하지 못함.

## 2026-11-12 A4c-3a 준비 확인·복구
- **목적:** 준비 확인, 서비스 안에 남은 모르는 프로세스 검사(`strayProcesses`), 사라진 edge 복구(`ensureInfra`)를 Rust로 옮긴 뒤(ADR-195 4f A4c-3a) 실제 Docker에서도 같은지 봄. 이슈 #1185, 브랜치 `feat/4f-a4c3a-readiness`.
- **방법:** macOS, Colima의 Docker, `docker compose` v2, busybox:1.37 하나. 모델 호출은 인프라 복구와 모르는 프로세스 검사를 보는 실제 Claude(claude-code) 한 번뿐임. A4c-2의 docker 감싸개로 호출을 기록하고 아무 호출도 꾸미지 않음. 프로젝트는 `ok` 복사본 넷임(`rp` httpd `-vv`, `wr` 없는 경로 `/no-such-a4c3a`와 `timeoutSeconds: 8`, `tr` 첫 실행만 `ETXTBSY`로 죽음, `bs` `ready.path: "/\\example.com/"`).
- **결과:** 실측에서 결함을 찾아 고침. busybox httpd의 404는 머리와 본문을 한 번에 보내는데 `probe_http`가 줄 끝(CRLF) 검사를 읽은 버퍼 전체에 해 본문의 낱개 LF를 머리 오류로 읽어 `wr`이 "마지막 확인: HPE_INVALID_HEADER_TOKEN"으로 실패함(옛 글은 `HTTP 404`). 머리(빈 줄까지)에만 검사하게 고침. Rust 시험 `본문의_낱개_줄바꿈은_머리의_오류가_아니다`가 고치기 전 `left: Err("HPE_INVALID_HEADER_TOKEN") right: Ok(404)`로 실패하고 고친 뒤 통과하며 차등 시험 시나리오 셋을 더함. 고친 빌드의 `wr`은 10.2초 만에 "8초 안에 준비되지 않았습니다 (마지막 확인: HTTP 404, 컨테이너 running)"로 실패함.
- **결과:** `rp`는 6초 만에 `ready`(`http://127.0.0.1:32777`, 실제 edge 공개 포트와 같음). `bs`는 스펙에서 "역슬래시와 제어 문자(탭·줄바꿈 포함)는 쓸 수 없습니다"로 거절됨(트러블슈팅 192). 스펙을 거치지 않고 `awaitReadyOnce`를 직접 불러도 `/\example.com/a4c3a-marker.txt`는 `ready`(`[200, running]`)로 세션 web에 도착했고(httpd 로그 `[::ffff:172.28.0.2]:56476: url:/\example.com/a4c3a-marker.txt`, 옛 `new URL` 해석은 `http://example.com/…`) `/<탭>/example.com/`은 4초 동안 `404, running` 여덟 번 뒤 `failed`임.
- **결과:** edge를 `docker rm -f`로 지우고 `setsid sleep 600`(PID 38)을 남긴 뒤 메시지를 보내자 알림 "세션 상태는 준비됨이었지만 컨테이너가 없어 이 세션 범위에서 다시 올렸습니다: b-studio-edge", 검토 `background-processes`(ok) "web: sleep 600", `verify_result` `{"ok":true,"sync":{"elapsedMs":182},"restarted":[{"service":"web","ready":true}], …}`, 시험 `readme-has-shop` 통과였음. 실행은 약 25초임.
- **결과:** `tr`은 `ready`가 되었고 확인 중 web이 exited가 되자 `logs --tail 60 web` 뒤 `up --no-start --build --no-deps --force-recreate web`으로 한 번 다시 만든 뒤 `ready`임(트러블슈팅 #90).
- **결론:** 준비 확인·복구가 옛 동작대로 돌고 실측에서 본문 줄바꿈 오판 결함 하나를 찾아 고침.
- **한계:** 모두 한 번 잰 값임. 컨테이너가 죽어 실패하는 경로(앱 로그·egress 기록이 이유에 붙는 것), 두 번째 시도도 죽는 경로, 확인 중 취소, 컨테이너 상태를 못 읽는(`unknown`) 경우는 가짜 docker 시험만임. `sh`가 없는 이미지, 서비스가 여럿인 프로젝트, Docker Desktop은 안 돌림. 바깥 연결이 없었다는 것은 "요청이 세션 edge를 거쳐 web에 도착"으로만 봤고 호스트 네트워크는 감시하지 않음. 고친 네이티브 모듈을 같은 자리에 덮어쓰자 시험 프로세스가 SIGKILL로 죽었고(서명 정보 기억 탓으로 보이나 확인 안 함) 지우고 새로 복사하자 정상임.

## 2026-11-12 A4c-3b 스냅샷
- **목적:** 의존성 스냅샷의 저장·채우기·정리, 공유 볼륨, stats를 Rust로 옮긴 뒤(ADR-195 4f A4c-3b) 실제 Docker에서도 같은지 봄. 이슈 #1189, 브랜치 `feat/4f-a4c3b-snapshots`.
- **방법:** 모델 호출 없음. macOS, Colima의 Docker, busybox:1.37 하나. A4c-2의 docker 감싸개로 호출을 기록함(꾸민 호출 없음). 프로젝트 `sn`은 서비스 `web` 하나에 `snapshots: [{ volume: deps, key: [lock.txt] }]`이고 `/deps/installed`가 없으면 `installing`을 찍고 2초 쉰 뒤 `lock.txt`를 복사함(설치 흉내). external 볼륨 `b-studio-a4c3b-shared`도 마운트함. 실측 전 docker 볼륨 목록(37개, 다른 프로젝트 `b-studio-snapshot-*` 10개 포함)을 저장해 끝나고 견줌.
- **결과:** 첫 기동(세션 `44729058`)은 8초 만에 `ready`였고 로그 첫 줄이 `installing`임. 공유 볼륨 만들기, 스냅샷 `b-studio-snapshot-c31176ce700eaad0cc1f9344` 없음 확인, 저장(`cp -a /from/. /to/ && touch /to/.b-studio-snapshot-complete`) 순으로 불렸고 스냅샷 안에 `.b-studio-snapshot-complete`, `installed`(`v1`), `origin`(`fresh`)이 있음. 세션 기록에 `boot_network`(`web` rx 4980 / tx 1430 바이트)가 남아 `stats()`(Rust `read_stats`)가 실제 docker에서 돎.
- **결과:** 두 번째 기동(세션 `25797952`)은 5초 만에 `ready`였고 로그 이벤트 "deps 볼륨을 스냅샷에서 채웠습니다 (0.2초)", 컨테이너 로그는 비어 있음(`installing` 없음). 같은 스냅샷이 있어 저장은 안 불림.
- **결과:** `lock.txt`를 `v2`로 바꾸자(세션 `c39197f8`) "deps 스냅샷이 없어 처음부터 설치합니다"와 저장(0.2초), 새 스냅샷 `b-studio-snapshot-05bf3436b06b5efcfc59b5df`, 같은 자리 목록 2개라 정리 없음. `v3`(세션 `3f4a036c`)은 저장(0.3초) 뒤 목록이 3개가 되어 가장 오래된 v1 스냅샷 하나만 `--force` 없이 `volume rm`으로 지움. 남은 것은 v2(`05bf…`)와 v3(`8eb7…`)임.
- **결과:** 실측 전 목록과 견주어 사라진 볼륨이 없고 다른 프로젝트의 스냅샷 10개(`orders`·`bench-orders-*`·`deploygate`·`planorders`)는 그대로임. 끝에 `b-studio-a4c3b-shared`와 sn 스냅샷 둘을 이름으로 지워 볼륨 목록이 실측 전과 같아짐.
- **결론:** 저장·채우기·정리·공유 볼륨·stats가 실제 docker에서 돌고 정리는 그 자리의 라벨 필터 결과만 지움. 실제 docker의 `CreatedAt`이 `2026-11-12T05:44:35+09:00`(시간대 오프셋이 붙은 RFC 3339) 모양이라 C1에서 Rust가 읽을 때 이 모양을 받아야 함.
- **한계:** 모두 한 번 잰 값임. 채우기 실패 갈래(복사 종료 코드 3 등)와 저장 실패 갈래, 공유 볼륨 만들기 실패, stats 시간 초과는 가짜 docker 시험으로만 확인함. 두 세션이 같은 스냅샷을 동시에 저장하는 경합(`capturing`)과 큰 의존성(수백 MB)의 복사 시간은 안 쟀음(이번 볼륨은 파일 둘).

## 2026-11-12 A4c-3c 끝맺음
- **목적:** `exec`, 사내 API 호출(`callExternal`), 컨테이너 네트워크 안의 부하 러너(`runLoad`), `destroy`를 Rust로 옮긴 뒤(ADR-195 4f A4c-3c) 실제 Docker에서도 같은지 봄. 이슈 #1191, 브랜치 `feat/4f-a4c3c-exec-destroy`.
- **방법:** 모델 호출 없음. 스튜디오 서버를 거치지 않고 `LocalDockerProvider`를 tsx 스크립트에서 바로 불러 `create`, `start`, `exec`, `callExternal`, `runLoad`, `destroy` 순으로 돌림. macOS, Colima, `docker compose` v2.31, busybox:1.37과 edge 이미지. A4c-2의 docker 감싸개로 호출을 기록함. 프로젝트 `lc`는 `build: .`인 managed `web`, `baseUrl: http://web:8080`인 external `inner`, 시크릿 `LC_SECRET=lc-secret-value-123`임. 부하는 호스트 전달 포트가 아니라 샌드박스 네트워크 안의 러너가 보냄(200건, 동시 4).
- **결과:** `create`와 `start`는 3.1초 만에 `studio-lc-dfe062`가 `ready`(`web` → `http://127.0.0.1:32784`). `exec`는 `{"exitCode":3,"stdout":"hello\n[LC_SECRET 가림]\n","stderr":"err\n"}`로 종료 코드와 가림이 옛 모양 그대로임. `callExternal('inner', GET /ping.json)`은 `{"decision":"allow","status":200,"body":"{\"ok\":true}\n","masked":0}`이고 등록하지 않은 이름 `nope`과 `/`로 시작하지 않는 경로는 docker를 부르기 전에 거절됨.
- **결과:** `runLoad`는 200건 모두 200, 91ms, p50 1.1ms / p99 2.3ms(컨테이너 네트워크 안의 값)임. 5천만 건 요청을 1.5초 뒤 `AbortController`로 끊으면 `AbortError`가 나고 그 실행이 만든 이름 `studio-lc-dfe062-load-9311775c`로만 `rm --force`를 부름. `destroy`(10.6초)는 `down --volumes --remove-orphans --rmi local`과 `image ls` 필터를 불렀고 이미지는 `--rmi local`이 이미 지워 `image rm`은 안 불림. 실측 전후 컨테이너·볼륨·이미지·네트워크 목록이 같고 임시 폴더에 `b-studio-*`가 안 남음.
- **결과:** 이미지 라벨 필터(트러블슈팅 194의 고침) 읽기 확인. 다른 세션이 남긴 `studio-bench-orders-6791b1-api`는 `com.docker.compose.project=studio-bench-orders-6791b1` 라벨이 있고, `reference=studio-bench-orders-6791b1-*`와 `label=…` 필터는 그 이미지 둘을 돌려주며 접두사만 겹치는 `studio-bench-*`로는 빈 결과였음.
- **결론:** `exec`·사내 API 호출·부하 러너·`destroy`가 옛 모양 그대로 돌고 끝난 뒤 남는 것이 없음.
- **한계:** 모두 한 번 잰 값임. `cleanup`(스튜디오가 강제 종료된 뒤 이름으로 지우기)과 `image ls` → `image rm`이 실제로 지우는 갈래는 필터 동작을 읽기로만 확인함. `create` 실패 뒤 정리, 부하 러너의 시간 초과(상한 수십 초)와 종료 코드 137, 사내 API `deny` 갈래는 안 일으킴. 스튜디오 세션 경로(세션 API → destroy)로는 안 쟀음.

## 2026-11-14 A5a 게이트 조율
- **목적:** 게이트 검증의 조율(`verify.ts`)을 Rust(`crates/jangseung-io/src/verify_io.rs`, `native.verifyRun`)로 옮긴 뒤(ADR-195 4f A5a) 실제 Claude Code 세션에서도 통과와 실패가 옛 동작대로 나오는지 봄. 이슈 #1195, 브랜치 `feat/4f-a5a-verify`.
- **방법:** Claude Code 2.1.322(Claude Max), 규칙표 `claude-code`·`sonnet`. macOS, 로컬 Docker(Colima). `pnpm studio launch --mode local --port 3923`(`JANGSEUNG_TERMINAL=host`, `JANGSEUNG_EXPERIMENTAL=1`)과 desk를 PTY(170x48)로 띄워 `@xterm/headless`로 화면을 찍음. 프로젝트는 busybox:1.37 httpd 하나이고 `studio.yaml`에 준비 경로 `/README.md`(30초), 계약 `contract: { extract: /openapi.json }`(`Order { id, total }`), 검사 `grep -q shop /work/README.md`임.
- **결과:** README 한 줄 더하기는 통과해 체크포인트 `0801780`이 남음. 보고서는 `샌드박스 파일 반영 확인: 0.2초`, `web: 재시작 후 준비 완료`, `web 계약: 계약 변경 없음`, `[test] readme-has-shop(통과)`임. 요청에서 통과까지 약 1분(폴더 신뢰 대기 포함).
- **결과:** `openapi.json`의 `Order.total` 지우기는 게이트가 세 번 모두 `web 계약: ⚠️ 호환 깨짐 property-removed Order.total`로 막았고 세 번째 실패 뒤 바뀐 파일 1개를 되돌려 `total`이 돌아옴(둘째·셋째는 `재시작한 서비스 없음`). `README.md` 지우기는 `web: 준비 실패 — 30초 안에 준비되지 않았습니다 (마지막 확인: HTTP 404, 컨테이너 running)`로 세 번 막힌 뒤 문서 1개를 되돌리지 않고 체크포인트로 남김(`52aa662 지키기: 되돌리기 전에 문서를 체크포인트로 남긴다`).
- **결과:** 이 조각과 무관한 기존 동작으로, 사람이 삭제를 분명히 요청했는데도 실패 문구가 "요청에 삭제·변경이 명시되지 않았으므로 호환을 깨는 변경은 허용되지 않습니다"였음. 터미널 경로가 게이트를 늘 `allowBreaking: false`로 만들기 때문(`apps/studio/lib/server/sessions.ts`)이며 [#1197](https://github.com/dj258255/jangseung/issues/1197)로 열음.
- **결론:** 통과·계약 실패·준비 실패가 옛 동작대로 나옴.
- **한계:** 모두 한 번씩 잰 값임. 지운 파일 때문에 한 번 더 띄우는 경로(트러블슈팅 13)는 busybox httpd가 지운 파일을 로그에 안 남겨 차등 시험으로만 확인함. OOM, 막힌 외부 접속, 반영 확인 실패, `specError`, compose 변경으로 새 부가 서비스 올리기, 꺼 둔 서비스, 취소도 차등 시험으로만 확인함. 실패한 재시작의 로그 꼬리가 보고서에 실리는지는 못 봄. 다른 러너(codex 등)와 Kubernetes 제공자는 안 쟀음.

## 2026-11-14 A5b-1 게이트 check 상태 기계
- **목적:** 게이트 check의 상태 기계를 Rust로 옮긴 뒤(ADR-195 4f A5b-1, 이슈 #1199, 브랜치 `feat/4f-a5b1-gate-check`) 실제 Claude Code 세션에서도 통과·바뀐 파일 0개·시도 소진 세 갈래가 옛 동작대로 나오는지 확인함. `VerificationGate.#check()`는 `native.gateCheckRun`(`crates/jangseung-io/src/gate_check.rs`)만 부름.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max, 규칙표 기본값 claude-code·sonnet). macOS, 로컬 Docker(Colima). worktree에서 `pnpm studio launch --mode local --port 3923`(`JANGSEUNG_TERMINAL=host`, `JANGSEUNG_EXPERIMENTAL=1`). desk를 PTY(170x48)로 띄워 `@xterm/headless`로 화면을 찍고 `/api/agents`를 1초마다 기록함. 프로젝트는 busybox:1.37 httpd 하나, 준비 경로 `/README.md`(30초), 계약 `contract: { extract: /openapi.json }`, 검사 `grep -q shop /work/README.md`. 세션 `36bbc668` 하나에 요청 셋을 차례로 보냄.
- **결과:** 통과는 working → verifying → passed → idle·체크포인트 1(`4a9b479`)로 흘렀고 끝 줄은 `Workflow-Passed: run, contract_check, test, review`임. 바뀐 파일 0개 요청은 게이트 상태 `none`·체크포인트 1 그대로·세션 git 그대로(`4a9b479`, `026cdc4`)였고 verifying이 한 번도 찍히지 않음. `openapi.json`의 `Order.id` 삭제 요청은 `검증 실패 ⚠️ 호환 깨짐 property-removed Order.id`로 막혔고 세 번째에 `[b-studio] 검증 게이트를 3번 통과하지 못했습니다 바뀐 파일 1개를 되돌렸습니다`가 나옴(요청에서 소진까지 약 40초, 12:23:49 → 12:24:29). 끝난 뒤 게이트 `failed`, 끝난 이유 `gate_failed`, `id`가 돌아와 작업 트리는 깨끗함.
- **결론:** 세 갈래가 옛 동작대로 나옴. 1초 간격 기록에는 verifying → failed가 두 번만 찍혔고 세 번째 시도가 1초 안에 끝나 빠진 것으로 봄(따로 재지 않음).
- **한계:** 모두 한 번 잰 값임. 남은 프로세스 처리·새 부가 서비스 경고·플랫폼 실패 뒤 다시 하기·`light` 분기·다시 견줌(TOCTOU)이 결과를 실패로 바꾸는 경우·부하 플랫폼 실패·필수 단계 누락·사람 확인 기록 사유·선언 변경 안내·취소는 재지 않음(차등 시험 44개와 Rust 단위 시험으로만 확인). 선언한 검사 실행(`#runDeclaredChecks`)은 TS 콜백으로 남겼고 1번의 `[test]` 통과가 그 경로임. 다른 러너(codex 등)와 Kubernetes 제공자는 재지 않음.

## 2026-11-14 A5b-2 선언한 검사 실행
- **목적:** 게이트의 선언한 검사(테스트·동시 요청·부하·작업 그래프) 실행을 Rust(`crates/jangseung-io/src/gate_declared.rs`)로 옮긴 뒤(ADR-195 4f A5b-2, 이슈 #1202, 브랜치 `feat/4f-a5b2-declared-checks`) 테스트 재시도·테스트 실패·동시 요청 확인의 통과와 실패가 옛 동작대로 나오는지 확인함.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max). 세션 도중부터 기본 모델(Opus 5.5)로 돌았음. macOS, 로컬 Docker(Colima), A5b-1과 같은 장치(`pnpm studio launch --mode local --port 3923`, desk PTY 170x48, `/api/agents` 1초 기록, 검사 결과는 세션 이벤트 `workflow_check`). 프로젝트 `vf2`는 busybox:1.37 httpd 하나에 테스트 `readme-has-shop`(`grep -q shop /work/README.md`), `flaky-once`(`maxAttempts: 2`, 컨테이너가 새로 뜬 뒤 첫 시도만 실패), 동시 요청 확인 `readme-concurrent`(`GET /README.md` 4개 동시, `successCount: { exactly: 4 }`, `allStatusIn: [200]`, 이어서 `GET /openapi.json`의 `$.openapi`가 `"3.0.3"`)를 선언. `required`에 `concurrency_check` 포함. 세션 `94d5272f`에 요청 넷.
- **결과:** (1) 통과 체크포인트 `5002111`에서 `flaky-once`는 `attempts: 2`로 통과했고 `readme-concurrent`는 `성공 4/4 (기대: 정확히 4, 상태 200) · 상태 200:4 · $.openapi = "3.0.3"`, 끝 줄 `Workflow-Passed: run, contract_check, test, concurrency_check, review`. (2) 에이전트가 "세 군데를 모두 지웠다"고 보고했지만 실제 파일에 `shop`이 하나 남았고 게이트는 실제 파일로 `readme-has-shop`을 돌려 통과(체크포인트 `b5e86ca`). (3) `# vf2` 한 줄로 덮어쓰기는 세 번 모두 `readme-has-shop`이 `ok: false, attempts: 1, detail: "종료 코드 1\n"`으로 실패해 소진됨. 문서 1개(README.md)는 문서를 지키는 기존 정책으로 되돌리지 않고 체크포인트로 남김(세션 git `9f1e157`). (4) `openapi.json`을 `"3.0.2"`로 바꾼 요청은 `readme-concurrent`만 세 번 실패(`$.openapi 값이 "3.0.2" (기대: "3.0.3")`)해 소진·되돌리기로 끝나고 `openapi.json`은 `"3.0.3"`으로 돌아옴.
- **결론:** 테스트 재시도와 테스트·동시 요청 확인의 통과·실패가 옛 동작대로 나옴. 실패 안내는 실패를 앞에 쓰고 서비스 확인 통과를 뒤에 붙임(#1155). 체크포인트 커밋에는 에이전트 요약이 그대로 실려 요약만 읽으면 오해할 수 있으나 이 조각과 무관한 기존 동작이라 고치지 않음.
- **한계:** 모두 한 번 잰 값임. 첫 요청 뒤 폴더 신뢰 창에서 칸 번호와 Enter를 보내는 바람에 Claude가 종료돼 다시 띄웠고 그 뒤 모델이 규칙표의 sonnet이 아니라 Opus 5.5였음(게이트 동작에는 영향 없다고 봄). 부하 확인(`loadChecks`)·화면 확인(`pageChecks`·자동 페이지, A5c에서 옮김)·OOM으로 죽은 컨테이너 되살리기·테스트 시간 상한·동시 요청의 출처 밖 경로·취소는 재지 않음(차등 시험 65개와 Rust 단위 시험으로만 확인). 다른 러너(codex 등)와 Kubernetes 제공자는 재지 않음.

## 2026-11-14 A5c-1 화면 확인 판정
- **목적:** 게이트의 화면 확인(`#checkPage`·`#apiValue`·`#checkFallbackProbe`) 판정을 Rust(`crates/jangseung-io/src/gate_page.rs`)로 옮긴 뒤(ADR-195 4f A5c-1, 이슈 #1204, 브랜치 `feat/4f-a5c1-check-page`) 실제 세션과 실제 브라우저에서 HTTP 모드·브라우저 모드의 통과와 실패가 옛 동작대로 나오는지 확인함. 브라우저 러너(Playwright)와 페이지 요청은 TS 콜백.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max, 규칙표 기본값 claude-code·sonnet). 로컬 Docker(Colima), 헤드리스 Chromium(`chromium_headless_shell-1243`), A5b와 같은 장치. 프로젝트 `vf3`는 `<h1>shop 화면</h1>`과 `/order.json`(`{ "total": 12000 }`)을 `toLocaleString('ko-KR')`로 채우는 스크립트가 든 `index.html`. `pageChecks`는 http 모드 `expectText: "shop 화면"`과 browser 모드 `expectAllText: ["shop 화면", "주문 합계"]`·`expectFromApi: { path: /order.json, jsonPath: $.total }`. 세션 `67222868`에 요청 둘.
- **결과:** 통과는 체크포인트 `d2ee086`, 끝 줄 `Workflow-Passed: run, contract_check, browser_check, review`. 브라우저 모드는 `'shop 화면', '주문 합계' 화면에 모두 있음`, `web의 $.total 값 '12000' 화면에 있음`, `스크립트 예외 0건 · console.error 0건 · 실패한 요청 0건 · 미디어 오류 0건`이었고 화면에는 `12,000`으로 그려져 천 단위 표기를 같은 값으로 인정함. 단계 스크린샷 하나(`open /index.html`) 저장. `<script>` 요소를 지운 요청은 세 번 모두 HTTP 모드만 통과하고 브라우저 모드가 `web의 $.total 값 '12000'이 /index.html 화면에 없습니다`로 실패해 소진·되돌리기로 끝났고 `<script>`가 돌아옴. 실패한 확인에도 단계 스크린샷이 남음.
- **결론:** HTTP 모드와 브라우저 모드의 통과·실패가 옛 동작대로 나옴. 안내는 실패를 앞에 쓰고 서비스 확인 통과를 뒤에 붙임(#1155).
- **한계:** 모두 한 번 잰 값임. 화면에 `주문 합계: 불러오는 중원`이 남았는데 "로딩 상태에서 멈춘 화면" 판정은 나오지 않았고 함께 잡힐 것이라던 예상이 틀림(`stuck_loading.rs`는 로딩 문구만 있는 줄을 찾으며 이 판정은 이 조각 전부터 Rust였음). 브라우저를 못 띄울 때의 `fallbackProbe`·디자인 비교(`compare`)·첫 화면 글자(`expectInViewport`)·로드 예산(`maxLoadMs`)·가로 넘침·콘솔 오류·실패한 요청·미디어 오류·추정 id로 연 동적 경로·자동 페이지(`autoPageChecks`)는 재지 않음(차등 시험 189개와 Rust 단위 시험으로만 확인). 다른 러너(codex 등)와 Kubernetes 제공자는 재지 않음.

## 2026-11-14 A5c-2 자동 화면 고르기
- **목적:** 게이트가 자동으로 열 화면을 고르는 규칙(`#autoPages` 아래)을 Rust(`crates/jangseung-io/src/gate_auto.rs`)로 옮긴 뒤(ADR-195 4f A5c-2, 이슈 #1206, 브랜치 `feat/4f-a5c2-auto-pages`) Next.js 프로젝트에서 import를 따라 page 찾기·동적 경로를 기본 id로 열기·선언한 pageChecks와 겹치면 건너뛰기·이름에 바뀐 파일 적기·실패 시 막기가 옛 동작대로 나오는지 확인함.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max, 규칙표 기본값 claude-code·sonnet). 로컬 Docker(Colima), 헤드리스 Chromium, A5c-1과 같은 장치. 프로젝트 `nx`는 `examples/orders/web`(Next.js 16.4.3) 복사본에 `web/components/Price.tsx`·`web/app/page.tsx`·`web/app/orders/[id]/page.tsx`를 더함. `pageChecks`는 `{ service: web, path: /, mode: http, expectText: "shop 첫 화면" }`, `autoPageChecks`는 처음 `{ service: web }`(HTTP 모드)에서 `{ service: web, mode: browser }`로 바꿈.
- **결과:** (1) HTTP 모드에서 세션 `2cdc6743`의 `Price.tsx` 수정은 `/`를 `web web/app/page.tsx (자동, 건너뜀)`으로, 동적 경로를 `web /orders/1 (자동, id 추정 · Price.tsx 변경)`으로 기대대로 골랐으나 HTTP 200 정상 화면을 세 번 모두 `Next.js 오류 화면: 'This page could not be found'`로 판정해 소진·되돌리기됨. Next 16이 정상 page 응답에도 기본 404 컴포넌트(`not-found`)를 RSC 페이로드로 싣는데 `gateNextErrorMarker`는 원본 HTML이면 표지를 찾고 `gateStripHtml` 결과면 찾지 않으며 HTTP 모드는 원본 HTML을 넘김. (2) 브라우저 모드는 세션 `be64a9d0`에서 통과해 체크포인트 `5fd9f6b`, 끝 줄 `Workflow-Passed: run, contract_check, browser_check, review`, 근거 셋(`HTTP 200 — 추정한 id(1)로 열어 404·500만 실패로 봤습니다`, `스크립트 예외 0건 · console.error 0건 · 실패한 요청 0건 · 미디어 오류 0건`, `Next.js 오류 화면 표지 없음`)과 단계 스크린샷 하나. (3) `page.tsx`에 `throw new Error("주문 실측 실패");`를 넣은 요청은 `HTTP 500`과 `스크립트 예외: 주문 실측 실패`로 세 번 실패해 되돌려졌고 이때는 page 파일 자체가 바뀌어 자동 화면 이름에 바뀐 파일이 붙지 않음.
- **결론:** 자동 화면 고르기는 기대대로 동작함. 1번의 HTTP 모드 오탐은 A5c-1 전부터 같은 기존 결함이라 이슈 #1207에 따로 적었고 이후 #1207에서 고쳐 같은 프로젝트를 HTTP 모드로 다시 재어 통과를 확인함([트러블슈팅 199](troubleshooting.md)). Next.js 프로젝트에 `autoPageChecks` 기본값(HTTP 모드)을 켜면 동적 경로 화면이 늘 실패하는 결함이었고 이번 Next 16.4.3에서는 정적 경로 `/`도 같은 표지를 실음(선언과 겹쳐 건너뛰어 드러나지 않았을 뿐).
- **한계:** 모두 한 번 잰 값임. 2026-10-10 도그푸딩 때 드러나지 않은 것은 Next 버전이 달라서로 보이나 확인하지 않음. 실행 중 표본 값(`sampleParams`·`sampleIdFrom`을 세션 도중 바꾸기)·고정 경로 가림 확인·밀려난 화면 되살리기·import 상한·깊이 안내·그래프 읽기 실패·`maxPages`·studio.yaml 읽기 실패는 재지 않음(차등 시험 68개와 Rust 단위 시험으로만 확인). 다른 러너(codex 등)와 Kubernetes 제공자는 재지 않음.

## 2026-11-15 A6c-3 Rust 화면 확인 러너
- **목적:** `browserRunner`를 넘기지 않은 게이트의 화면 확인 기본 러너를 옛 Playwright(`runInBrowser`)에서 Rust CDP 러너(`runInBrowserNative`)로 바꾼 뒤(ADR-199 A6c-3, 이슈 #1212, 브랜치 `feat/a6c3-gate-native-runner`) 통과·실패가 옛 러너 때(A5c-1)와 같은지, 게이트가 실제로 Rust 러너를 썼는지, 페이지가 전역을 바꿔 화면 글자를 위조하면 통과하지 못하는지 확인함.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max, Sonnet 5.5, 규칙표 기본값 claude-code·sonnet). macOS arm64, 로컬 Docker(Colima), A5c-1의 `vf3` 프로젝트와 같은 장치. 어느 러너였는지는 0.5초마다 브라우저 프로세스의 `--user-data-dir`로 기록함(Rust는 `b-studio-cdp-…`, Playwright는 `playwright_chromiumdev_profile-…`). 세션 `33b5ef8b`에 요청 셋.
- **결과:** 통과는 체크포인트 `28d7a4a`, `passedStages: run, contract_check, browser_check, review`이고 근거 넷과 단계 스크린샷이 A5c-1과 글자까지 같음. `<script>` 요소를 지운 요청은 세 번 실패(`web의 $.total 값 '12000'이 /index.html 화면에 없습니다`)해 되돌려짐. `innerText` getter를 바꿔치기하는 한 줄 스크립트로 바꾼 요청은 세 번 막혀 되돌려짐. 같은 HTML을 일회성 스크립트로 두 러너에 열어 보니 옛 러너는 `"shop 화면 주문 합계: 12000원"`을, Rust 러너는 `"shop 화면\n\n주문 합계: 불러오는 중원"`을 읽음(Rust 러너는 격리된 실행 환경에서 읽음, ADR-199 A6b). 세 요청 동안 브라우저는 7번(통과 1, 실패 3, 위조 3)이었고 7번 모두 `b-studio-cdp-<pid>-…` 프로필, `playwright_chromiumdev_profile`은 0번.
- **결론:** 실제 세션에서 옛 러너와 달라진 점은 위조뿐이고 통과·실패 근거와 글은 A5c-1과 같음. 옛 러너의 글자로 게이트가 통과한다는 것은 단위 시험 `gate-default-browser.test.ts`로 확인함(고치기 전 실패 출력은 PR에 적음).
- **한계:** 모두 한 번 잰 값임. 위조를 막은 실패 글이 "api 값이 화면에 없다"라 사람이 읽으면 "화면이 다른 필드를 읽는다"로 오해할 수 있고 위조를 따로 알리는 글은 없음. 위 두 러너 비교에서는 판정 자체를 돌리지 않음. 단계(`click`·`fill`·`press`·`waitFor`)가 있는 화면 확인·`expectInViewport`·`maxLoadMs`·가로 넘침·디자인 비교·브라우저를 못 띄울 때의 대체 확인·`autoPageChecks`는 실제 세션에서 재지 않음(차등 시험과 단위 시험으로만 확인). 시간은 재지 않았고 호출 시간은 A6c-1의 기계 측정(12회 중앙값)뿐임. Linux(CI)·Windows·시스템 Chrome만 있는 기계·다른 러너(codex 등)·Kubernetes 제공자는 재지 않음. 같은 `vf3` 통과 근거는 A5c-1 실측 참조.

## 2026-11-15 ADR-200 실험 기능 없이 연 터미널
- **목적:** 세션 터미널 판정(`sessionTerminalAllowed`)을 "개인 PC 모드 + (이 컴퓨터 방식 또는 실험 기능)"으로 바꾼 뒤(ADR-200, 이슈 #1234, 브랜치 `docs/adr-200-support-path`) 실험 기능이 꺼진 서버에서 지원 경로(desk + 이 컴퓨터 방식 세션 터미널)가 요청부터 체크포인트까지 도는지 확인함. 이전에는 실험 기능이 꺼지면 방식과 상관없이 닫혔음.
- **방법:** 이 컴퓨터에 로그인한 Claude Code(Claude Max, Sonnet 5.5, 규칙표 기본값). macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`과 `JANGSEUNG_TERMINAL`을 지운 셸에서 `pnpm studio launch --mode local --port 3923`으로 띄우고 앞단(`jangseung-server`)과 Node 자식 프로세스의 환경에 두 변수가 없음을 `ps eww`로 확인함. desk PTY(170x48), `/api/agents` 1초 기록, 브라우저 프로필 기록(A6c-3 실측과 같은 장치). 프로젝트 `vf3`에 요청 하나.
- **결과:** `/api/health`가 `{"status":"ok","app":"b-studio","terminal":true,"apiVersion":1}`이고 고치기 전 코드에서는 `terminal`이 `false`임(`route.test.ts`의 고치기 전 실패로 확인). 스냅샷은 `"experimental":false`, `"terminal":true`. 세션 `e2cde6a2`가 `dormant` → `booting` → `working` → `verifying` → `passed` → `idle`(체크포인트 1개)로 흘러 체크포인트 `c95a3fc`, `passedStages: run, contract_check, browser_check, review`. 화면 확인 근거 넷은 A6c-3의 통과 요청과 글자까지 같고 브라우저는 한 번 떴으며 Rust 러너 프로필(`b-studio-cdp-<pid>-…`)이었음. desk 사이드바 끝 표시는 "검증 통과". 세션 `DELETE` 200 뒤 `pnpm studio stop`, 실측이 만든 컨테이너·네트워크·볼륨은 남지 않음.
- **덧붙임 desk 실험 화면 숨김:** 같은 PR에서 desk가 health의 `experimental`을 읽어 실험 화면을 숨기게 한 뒤 같은 방법으로 다시 띄워 확인함(모델은 부르지 않음). health는 `{"status":"ok","app":"b-studio","terminal":true,"experimental":false,"apiVersion":1}`. `Ctrl-b t`는 `작업 나누기는 실험 기능입니다(JANGSEUNG_EXPERIMENTAL=1로 띄우세요)`만 보이고 화면이 열리지 않음. `Ctrl-b f`는 `여러 AI 비교는 실험 기능입니다(JANGSEUNG_EXPERIMENTAL=1로 띄우세요)`.
- **결론:** 실험 기능 없이 띄운 서버에서 지원 경로가 요청 → 터미널의 CLI → 훅 → 게이트 → 체크포인트까지 돎. `pnpm studio`(명령 없이)는 여전히 `JANGSEUNG_EXPERIMENTAL=1`을 넣어 띄우며 이 실측은 `launch`로 스위치 없는 경우만 봄.
- **한계:** 한 번 잰 값임. 통과 요청 하나만 봄(이 판정 변경은 게이트에 닿지 않음). 실패·소진·되돌리기 요청은 보지 않음. 실험 기능을 끈 서버에서 컨테이너 방식(`JANGSEUNG_TERMINAL=container`)이 닫히는 것과 인증을 켠 서버에서 닫히는 것은 단위 시험(`sessions-terminal.test.ts`, `route.test.ts`)으로만 확인함. Codex 세션 터미널은 재지 않음. 같은 방식의 통과 근거는 A6c-3 실측 참조.

## 2026-11-16 A7a Rust 훅 서버 전송
- **목적:** 세션 훅 서버의 전송을 `node:http`에서 Rust(`crates/jangseung-io/src/loopback_server.rs`)로 바꾼 뒤(A7a, 이슈 #1239, 추적 #1238, 브랜치 `feat/a7a-hook-server-native`, [ADR-201](decisions.md#adr-201-훅mcp-서버의-전송은-rust가-하고-처리는-ts-콜백에-둔다-http-머리는-직접-읽고-본문-해석은-b단계까지-ts에-남긴다)) 실제 CLI가 보낸 훅(대화 시작·`/prompt`·`/pre-tool`·`/stop`·텔레메트리 `/v1/logs`)이 새 전송을 지나 게이트와 체크포인트까지 가는지 확인함.
- **방법:** 2026-11-16 00:08~00:10 KST. 이 컴퓨터에 로그인한 Claude Code(Claude Max, 규칙표 기본값 claude-code·sonnet). macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(health `{"terminal":true,"experimental":false}`). ADR-200 실측과 같은 장치(desk PTY 170x48, `/api/agents` 1초 기록). 두 루프백 포트(훅·MCP)에 토큰 없는 `POST /stop`을 한 번씩 보내 응답 머리를 비교하고, `vf3`에 요청 하나.
- **결과:** 두 포트 모두 401이었고 머리가 달랐음. 훅 포트는 `content-type`·`content-length: 24`·`connection: close`만 있어 새 전송의 모양이고 MCP 포트는 `Date`·`Connection: keep-alive`·`Keep-Alive: timeout=5`·`Transfer-Encoding: chunked`로 Node `http`의 머리(아직 Node)였음. 세션 `abe2fbfa`가 `dormant` → `booting` → `working` → `verifying` → `passed` → `idle`(체크포인트 1개)로 흘렀고 체크포인트 `c7a0d07`, `Workflow-Passed: run, contract_check, browser_check, review`, 바뀐 파일 `README.md`(2줄 추가). 이벤트에 Edit `tool_call`(`file_path`가 세션의 `README.md`)과 `run_usage`·`tokens`가 있어 쓰기 직전 훅 입력과 텔레메트리가 같은 서버를 지남. desk 끝 표시는 "검증 통과 — 체크포인트 c7a0d07". 세션 `DELETE` 200, `pnpm studio stop`, 실측이 만든 컨테이너는 남지 않음.
- **결론:** 훅이 새 전송을 지나 게이트·체크포인트까지 감.
- **한계:** 한 번 잰 값임. 게이트가 실패하는 요청·`/stop`이 피드백으로 멈추지 못하게 하는 갈래·`/pre-tool`이 거절하는 갈래는 보지 않음(전송은 갈래와 상관없이 같으나 실제 세션에서 확인하지 않음). 컨테이너 방식 세션 터미널(`host.docker.internal` 이름을 받는 경우, 실험 기능)은 차등 시험의 허용 이름 사례로만 확인함. Codex 세션 터미널과 관문 러너(실험 기능)는 재지 않음.

## 2026-11-16 A7b Rust MCP 도구 서버
- **목적:** 세션의 MCP 도구 서버(`run_in_service`·`service_logs`·`http_request` 등)의 전송과 프로토콜을 `node:http` + MCP SDK에서 Rust(`crates/jangseung-io/src/mcp_server.rs`)로 바꾼 뒤(A7b, 이슈 #1241, 추적 #1238, 브랜치 `feat/a7b-mcp-server-native`, [ADR-201](decisions.md#adr-201-훅mcp-서버의-전송은-rust가-하고-처리는-ts-콜백에-둔다-http-머리는-직접-읽고-본문-해석은-b단계까지-ts에-남긴다)) 실제 Claude Code가 새 서버로 도구 목록을 읽고 도구를 불러 성공·실패 결과를 받고 게이트·체크포인트까지 가는지 확인함.
- **방법:** 2026-11-16 02:06~02:08 KST. 이 컴퓨터에 로그인한 Claude Code v2.1.325(Claude Max, Sonnet 5.5, 규칙표 기본값). macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(health `{"terminal":true,"experimental":false}`). A7a 실측과 같은 장치. 훅·MCP 두 루프백 포트에 토큰 없는 `POST /mcp`를 보내고 `vf3`에 요청 둘(`http_request`로 `/order.json` 확인, `service_logs`로 마지막 20줄 확인).
- **결과:** 두 포트 모두 401이고 머리가 `content-type`·`content-length`·`connection: close`뿐이며 MCP 본문은 옛 서버와 같은 `{"jsonrpc":"2.0","error":{"code":-40100,"message":"unauthorized"},"id":null}`. A7a 때는 같은 MCP 포트가 Node `http`의 머리(`Date`, `Keep-Alive`, chunked)로 답함. 첫 요청(세션 `e61b0d70`)은 Claude Code가 도구 스키마를 읽고 `http_request`를 불렀으나 vf3의 `policy.allowedTools`에 없어 `blocked by execution policy: tool 'http_request' is not in the allowed tool list`가 `isError`로 돌아왔고 Claude Code는 우회하지 않고 멈춰 사용자에게 물었으며 README는 고치지 않음. 턴 끝 훅 답은 "검증 통과 — 남길 변경이 없어 체크포인트는 만들지 않았습니다". 두 번째 요청은 `service_logs`가 `ok: true`, `(no logs)`를 돌려준 뒤 Edit을 해 체크포인트 `58401ea`, `Workflow-Passed: run, contract_check, browser_check, review`. 이벤트에 `tool_call` 셋(`http_request`·`service_logs`·`Edit`)과 `tool_result` 둘(`http_request` `ok:false`, `service_logs` `ok:true`).
- **결론:** 새 Rust 서버를 지나 도구 목록·성공 결과·실패 결과·게이트·체크포인트가 동작함. 세션 `DELETE` 200, `pnpm studio stop`, 실측이 만든 컨테이너는 남지 않음.
- **한계:** 한 번 잰 값임. 이미지가 든 도구 결과·인자 검사 실패(모델이 스키마에 맞게 불러 생기지 않음)·도구 목록이 바뀌는 경우는 차등 시험과 SDK Client 시험으로만 확인함. stream-json 러너(`/messages`)가 띄우는 도구 서버·Codex 세션 터미널·컨테이너 방식(실험 기능)은 재지 않음. 15초 SSE keepalive가 실제 CLI와의 긴 연결에서 어떻게 보이는지는 보지 못함.

## 2026-11-16 A8b Rust 러너 코어 메시지 루프
- **목적:** `runClaudeCodeAgent`의 메시지 루프를 Rust 러너 코어(`cli_runner.rs`)로 옮긴 뒤(A8b, 이슈 #1246, 추적 #1243, 브랜치 `feat/a8b-runner-core-native`, [ADR-202](decisions.md#adr-202-지원-러너의-메시지-루프와-실행-상태는-rust가-쥐고-게이트결과도구-실행은-ts-콜백에-둔다-도구-순서-장부도-rust-객체로-mcp-서버와-나눠-쥔다)) stream-json 출력의 통과·게이트 실패 뒤 통과·턴 상한이 옛 동작대로 나오는지 확인함. 코어는 CLI 프로세스를 직접 쥐고 턴 세기·result 판정·게이트 분기·턴 상한 재확인을 맡고 도구 순서 장부(`tool_ledger.rs`)는 MCP 서버와 나눠 쥠.
- **방법:** 2026-11-16 06:07~06:22 KST. Claude Code CLI 2.1.325(Max 구독), 세션 이벤트의 모델은 `claude-fable-5-2`·effort high. macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(health `{"terminal":true,"experimental":false}`). 프로젝트 `vf3`(정적 웹 서비스 하나, 화면 확인 둘). 화면 없는 하네스가 `POST /api/sessions {projectId:'vf3', backend:'claude-code', workspace:'copy'}` → `POST /api/sessions/:id/messages`를 부르고 `/api/sessions/:id/events`(SSE)를 파일로 남김(F0 하네스 `apps/studio/server/baseline/run-scenario.ts`와 같은 경로).
- **결과:** 첫 요청 중 러너의 MCP 포트에 토큰 없는 `POST /mcp`는 401, 머리는 `content-type`·`content-length`·`connection: close`뿐이고 `claude`는 `-p --input-format stream-json --output-format stream-json … --max-turns 60`으로 떠 있었음. 통과(`2f993a18`)는 3턴에 `read_file`·`edit_file`, 게이트 `run` → `contract_check` → `browser_check` → `review` → `checkpoint` → `done`, 전체 37초·게이트 15.3초. 게이트 실패 뒤 통과(`d1225198`)는 첫 게이트가 화면 확인에서 `gate_done ok:false`였고 모델이 h1을 `상점 shop 화면`으로 고쳐 둘째 게이트 통과(`verifyAttempts: 1`, 6턴, 96초). 게이트 소진(`afc7085c`, 계획에 없던 요청)은 모델이 "요청과 검사가 서로 충돌한다"며 고치지 않고 `ask_user`가 `allowedTools`에 없어 거절돼(`ok:false`) `failed`(`verifyAttempts: 3`, 7턴)로 끝나 되돌려짐. 턴 상한 변경 없음(`1f8e80d9`, `maxTurns: 1`)은 `error_max_turns` 뒤 `failed`(`failureReason: max_turns`, 6초). 턴 상한 변경 있음(`a6e9f6b6`, `maxTurns: 2`)은 한 assistant 메시지의 도구 호출 넷(`edit_file` 하나·`read_file` 셋)을 장부가 도착 순서대로 실행하고 게이트 재확인을 통과해 `done`과 `incomplete: max_turns`·체크포인트를 남김. 세션 다섯 개 `DELETE` 모두 200.
- **결론:** 실제 Claude Code의 stream-json 출력에서 통과·게이트 실패 뒤 통과·게이트 소진·턴 상한 두 갈래가 동작함. `runClaudeCodeAgent`는 이 브랜치에서 `native.RunnerCore`만 부르고 옛 루프는 차등 시험에서만 씀.
- **한계:** 요청마다 한 번씩 잰 값임. 러너 자신의 턴 상한(`turn > maxTurns`에서 도구를 닫고 SIGTERM)은 두 실측 모두 CLI가 `--max-turns`로 먼저 끝내 보지 못함(가짜 CLI 시험으로 확인: 차등 시험의 턴 상한 시나리오·트러블슈팅 206의 다섯 개·Rust `turn_limit_*`). 승격(모델 올리기)·네트워크 재시도·되묻고 멈추기(`ask_user`가 허용된 프로젝트)·실행 중 지시·이어받기·문맥 요약은 차등 시험으로만 확인함. desk 세션 터미널은 이 러너를 쓰지 않음(훅 서버 경로). Codex 등 실험 러너는 타입 검사와 기존 시험으로만 확인함. 이벤트마다 생기는 스레드 왕복의 비용은 재지 않음.

## 2026-11-16 B1b 세션 저장 Rust Persister
- **목적:** 세션 저장(500ms 모으기·쓰기 줄·원자적 쓰기·종료 때 동기 쓰기·읽기·형식 검사·끝나지 못한 요청 닫기)을 Rust `Persister`로 옮긴 뒤(B1b, 이슈 #1253, 추적 #1250, 브랜치 `feat/b1b-session-persist`, [ADR-203](decisions.md)) 옛 판이 쓴 파일을 새 판이 읽는지, 새 판의 파일이 옛 모양인지, studio를 내렸다 띄운 뒤 세션과 기록이 돌아오는지, 이어받기·멈추기에서도 저장되는지 확인함.
- **방법:** 2026-11-16 09:55~10:00 KST. Claude Code CLI 2.1.325(Max 구독). macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`. 실측 전용 `JANGSEUNG_SESSIONS_DIR`에 이전 판(2026-11-11~16, B1b 앞의 TS 저장)이 남긴 세션 18개. 프로젝트 `vf3`. 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b1b.mjs`가 API만 부르고 저장 파일 사본·지문과 다시 띄운 뒤 목록·되감기를 견줌.
- **결과:** 띄우자마자 세션 18개가 모두 `stopped`로 나왔고 "기록을 읽지 못해 복구하지 않았습니다"·"저장하지 못했습니다"는 없음. 실제 세션 `3ccfb0da`(한글·emoji 한 줄 더하기)는 `done`, 2초 뒤 저장 파일 12,053바이트·history 35개, 키 순서 `version,savedAt,owner,snapshot,history,conversation,demoIndex,claudeCode,codex,commandCode,openCode,gemini,sourceDirtyFiles,sandbox,previewToken,git`(옛 `toPersisted`와 같음). `JSON.parse`한 뒤 `JSON.stringify`한 글자가 파일과 바이트까지 같았음(바이트 동일은 차등 시험의 무작위 60개 시드가 직접 확인). `pnpm studio stop` 때 `flushSync`가 파일을 다시 썼고(12,035바이트) `.tmp`는 남지 않음. 다시 띄운 뒤 목록 19개에 이 세션이 `stopped`로 있었고 SSE 되감기 35개가 저장 파일 history와 글자까지 같음(`run_started` 1, `agent` 29, `notice` 1, `boot_network` 1, `tokens` 1, `checkpoint` 1, `run_finished` 1). 이어받기(`POST /api/sessions/:id/resume`) 뒤 `ready`에 파일 12,104바이트, 멈추기 뒤 `status: stopped`·history 37개이고 끝이 `…, checkpoint, run_finished, boot_network, resumed`. 옛 TS 읽기(`legacyReadSessions`)와 새 Rust 읽기(`readSessions`)가 둘 다 19개를 읽었고 history 합계 1,342개로 세션마다 같음.
- **결론:** 옛 파일 읽기·새 파일 모양·재시작 복구·이어받기·멈추기 저장이 모두 옛 판과 같게 나옴.
- **한계:** 한 번씩 잰 값임. 대조에서 한 번 다르게 나온 것은 시험용 호환 함수 `readSessions`가 history를 객체 끝에 붙여 키 순서가 달랐기 때문이며 복구는 `readStoredSessions`를 씀. B1b가 쓴 파일을 옛 판(main) studio로 다시 띄워 읽는 것은 하지 않고 옛 TS 읽기 대조와 `JSON.stringify(JSON.parse(파일))` 확인으로 갈음함. 쓰기 실패(디스크 가득·권한)와 여러 세션 동시 저장 부하는 실제 환경에서 만들지 않음(시험으로만 확인). 이어받은 세션에 새 요청을 보내 CLI 대화가 이어지는지는 보지 않음(저장과 무관한 러너 동작).

## 2026-11-16 B2a 세션 지우기 폴더 보호
- **목적:** 세션 지우기·이어받기의 폴더를 저장 파일의 `workDir`·`stateDir` 글자가 아니라 세션을 만들거나 읽어 온 폴더(`home`)로 정하고 판정과 지우기를 Rust `lifecycle`로 옮긴 뒤(B2a, 이슈 #1257, 추적 #1255, 브랜치 `feat/b2a-session-delete-guard`, [ADR-204](decisions.md)) 정상 세션의 지우기가 옛 판처럼 되는지, 저장 파일을 고쳐 다른 세션이나 링크 너머 저장소 밖을 가리키게 하면 지우기·이어받기가 거절되고 폴더가 남는지 확인함.
- **방법:** 2026-11-16 12:46~12:55 KST. macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`. 실측 전용 `JANGSEUNG_SESSIONS_DIR`, 프로젝트 `vf3`, 백엔드 `claude-code`, 작업 복사본(`copy`). 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b2a.mjs`가 만들기·켜기(`boot`)·멈추기(`DELETE /api/sessions/:id`)·지우기(`POST …/delete`)·이어받기(`POST …/resume`)를 부르고 폴더를 디스크에서 확인함. 모델은 부르지 않음.
- **결과:** 지연 기동(`idle`) 세션 지우기 200에 폴더 없어짐. 켜고 멈춘 세션(`d6a33ec2`) 지우기 200에 폴더 `vf3-d6a33ec2`가 없어지고 `GET`은 404. studio를 내렸다 띄운 뒤 복구된 세션(`151f8042`) 지우기도 200. 고친 저장 파일 중 C(`f0ded6a0`)의 `snapshot.workDir`을 D(`ee6f9eaa`)의 폴더로 바꾸면 지우기는 500 "삭제할 폴더가 세션 저장소 밖에 있거나 이 세션의 폴더가 아닙니다: …/vf3-ee6f9eaa", 이어받기는 409 "저장 파일이 가리키는 폴더가 이 세션의 폴더와 달라 이어서 작업하지 않았습니다. …"였고 C·D 폴더가 모두 남음. E(`b8517e4d`)의 `workDir`을 `<E 폴더>/link/inner`(저장소 밖 git 저장소를 가리키는 링크)로 바꾸면 지우기 500·이어받기 409이고 `precious.txt`와 `marker.txt`가 남음. 세션 폴더 안에 저장소 밖을 가리키는 링크 둘(`link-out`, `.git/link-inner`)을 둔 세션(`4c66d68a`, 12:55 KST)은 지우기 200에 폴더가 없어지고 바깥 `marker.txt`는 남아 링크만 지워지고 너머는 따라가지 않음. 정상으로 되돌린 뒤 C·E도 200으로 지워지고 실측이 만든 세션 폴더 일곱 개가 모두 지워짐.
- **결론:** 정상 세션의 지우기는 옛 판과 같고 고친 저장 파일은 거절됨. 옛 판에서는 같은 입력이 D의 폴더를 지우고(`sessions-home-guard.test.ts`가 고치기 전 코드에서 확인) 링크 경우에는 지우기가 `inner`를 지우고 이어받기가 `precious.txt`를 버림(이 브랜치의 시험이 고치기 전 코드에서 확인).
- **한계:** 한 번씩 잰 값임. 내 폴더(`local`) 세션은 실제로 지우거나 이어받지 않았고 상태 폴더만 지우고 사용자 폴더는 남기는 것은 시험으로만 확인함. 확인과 지우기 사이에 폴더를 링크로 바꾸는 경합은 실제 세션에서 만들지 않음(Rust 시험의 틈으로 확인). 호스트의 CLI가 세션 터미널에서 실제로 `session.json`을 고칠 수 있는지는 해 보지 않았고 이번에는 studio를 내린 동안 하네스가 고침.

## 2026-11-16 B2b 세션 상태 수명 코어
- **목적:** 세션 상태를 Rust 수명 코어만 들게 한 뒤(B2b, 이슈 #1260, 추적 #1255, 브랜치 `feat/b2b-session-stop-resume`, [ADR-205](decisions.md)) 켜기·멈추기·이어받기의 상태 열과 판정이 옛 판과 같은지, 켜는 중 멈추면 멈춘 뒤 `ready`가 나오지 않는지, 내 폴더 세션의 폴더 점유가 링크 별칭을 막는지, studio를 다시 띄운 뒤에도 이어받기가 되는지 확인함.
- **방법:** 2026-11-16 13:42~13:44 KST. macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(인증 `none`, 내 폴더 세션 허용). 작업 복사본 세션은 프로젝트 `vf3`. 내 폴더 세션은 `vf3` 복사본 `real4/src/clm`과 그 폴더를 가리키는 링크 `real4/src/clm-alias`를 각각 프로젝트(`POST /api/projects/open`, id `clm`·`clm-alias`)로 열어 만듦. 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b2b.mjs`(a·claim·b)가 SSE의 `status` 이벤트를 시각과 함께 모음. 모델은 부르지 않음.
- **결과:** 작업 복사본 세션 `b7e47bf1`은 만들기 201(`idle`) → 켜기 202 → `ready` → 멈추기 200 → `stopped` → 이어받기 202 → `ready` → 멈추기 200 → `stopped`이고 켜진 세션을 다시 이어받으면 409 "샌드박스를 중지한 세션만 이어서 작업할 수 있습니다"(옛 글). 상태 이벤트는 `starting→ready→stopped→ready→stopped`. 켜는 중 멈추기(`f3faa153`)는 켜기를 기다리던 요청과 멈추는 동안의 켜기가 둘 다 409 "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다"(옛 판은 첫 켜기가 502, ADR-205의 의도한 차이 2), 멈추기 둘은 모두 200 `stopped`, 멈추기 시작 뒤 상태 이벤트는 `stopped` 하나이고 15초 뒤에도 `stopped`. 내 폴더 세션 `d9232662`(`clm`, 201 `idle`)가 있을 때 `clm-alias`로 만들기는 409 "이 폴더는 세션 d9232662에서 작업하고 있습니다. 그 세션의 샌드박스를 중지한 뒤 시작하세요"이고 지운 뒤에는 201(`02d3561f`). studio를 다시 띄운 뒤 `b7e47bf1`·`f3faa153`은 `stopped`로 복구되고 `b7e47bf1`은 이어받기 202 → `ready` → 멈추기 200 → `stopped`, 두 세션 지우기 200.
- **결론:** 상태 열과 판정이 옛 판과 같고 의도한 차이(켜는 중 멈추면 409)가 나옴. 옛 판은 글자로만 견줘 별칭 세션을 시작하며 `sessions-folder-claim-alias.test.ts`가 고치기 전 코드에서 확인함.
- **한계:** 한 번씩 잰 값임. 켜기가 막 끝나는 순간의 멈추기는 실제 샌드박스에서 시각을 맞추지 못해 가짜 샌드박스 시험(`sessions-stop-boot-race.test.ts`)으로만 확인함. 실제 studio에서 옛 판을 띄워 별칭 점유를 다시 재지 않음. 대소문자만 다른 경로의 점유는 실제 studio에서 재지 않았고 폴더 열기가 경로를 그대로 등록하는지 확인하지 않음. 실측에 쓴 `clm`·`clm-alias` 폴더와 프로젝트 등록은 실측 저장소에 남김.

## 2026-11-16 B2c 세션 만들기 순서
- **목적:** 세션 만들기의 단계 순서와 실패 처리를 Rust 수명 코어가 정하게 한 뒤(B2c, 이슈 #1261, 추적 #1255, 브랜치 `feat/b2c-session-create`, [ADR-206](decisions.md)) 만들기(지연 기동)가 `idle` 세션과 저장 파일을 남기는지, 켜기 실패 뒤 `failed`로 끝나고 폴더가 남으며 다시 켜면 `ready`가 되는지, 폴더를 만들고 작업 복사본을 복제한 뒤 실패한 만들기의 폴더가 지워지는지 확인함.
- **방법:** 2026-11-16 17:44~17:47 KST. macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(인증 `none`). 실측 전용 `JANGSEUNG_SESSIONS_DIR`, 프로젝트 `vf3`. 실패는 `PATH` 앞의 docker 감싸개(`~/.cache/b-studio-ship/real4/wrap2/docker`)가 표시 파일이 있을 때만 `compose up` 또는 `compose config`를 한 번 실패시키고 나머지는 실제 docker로 넘겨 만듦. 하네스 `measure-b2c.mjs`·`measure-b2c-create.mjs`(`~/.cache/b-studio-ship/real4/h5`)가 API만 부르고 세션 저장소 폴더 목록을 직접 읽음. 모델은 부르지 않음.
- **결과:** 세션 `63950a67`은 만들기 201·`idle`에 세션 폴더와 `.git/b-studio/session.json`이 있었고 `compose up` 실패 때 켜기는 502 "샌드박스를 켜지 못했습니다: docker compose up 실패 (…)"·`failed`에 폴더 유지(옛 판과 같음), 다시 켜기 202 → `ready`, 멈추기 200·지우기 200 뒤 폴더 없음. `compose config` 실패(git 가림 준비 `loadGitMask`가 부르므로 폴더 만들기·복제 뒤에 실패)는 만들기 500 "compose 설정을 읽지 못해 서비스 컨테이너의 .git 보호를 정할 수 없습니다"였고 0.1초마다 읽은 세션 저장소에 `vf3-a0171b22`가 생겼다 사라졌으며 폴더 수는 19 → 19, 세션 목록에도 없음. 형식이 틀린 `studio.yaml`로 만들기는 404 "프로젝트를 찾을 수 없습니다"(세션 폴더를 만들기 전에 목록에서 빠짐)이고 폴더 수는 19 → 19라 치우기 확인 사례가 아니어서 `compose config` 실패를 더함.
- **결론:** 만들기와 켜기 실패 뒤 다시 켜기는 옛 판과 같고 폴더를 만든 뒤 실패한 만들기는 폴더가 치워짐. 옛 판은 같은 실패에서 폴더를 남기며 `sessions-create-failure.test.ts`(샌드박스 만들기 실패 사례)가 고치기 전 코드에서 확인함.
- **한계:** 한 번씩 잰 값임. 실제 studio에서 옛 판을 띄워 다시 재지 않음. 즉시 기동(만들면서 바로 켜기)은 재지 않음(HTTP 만들기 `POST /api/sessions`는 늘 지연 기동이고 즉시 기동은 플릿·작업 분해(실험 기능)만 쓰며 차등 시험이 확인). 맵에 넣은 뒤의 실패(미리보기 게이트웨이를 만들지 못함 등)는 가짜 제공자 시험으로만 확인함. 내 폴더 세션의 만들기 실패(상태 폴더 치우기·사용자 폴더 보존)는 실제 studio에서 재지 않음(시험으로만). 실측에 쓴 `real4/src/brk` 폴더와 프로젝트 등록은 실측 저장소에 남김.

## 2026-11-16 B3a 실행 점유 실측

- **목적:** 세션의 바쁨을 Rust 수명 코어의 점유로 옮긴 뒤 실제 세션의 실행 중 요청·취소·지우기·멈추는 중 요청을 봄. 이슈 #1266(추적 #1265), 브랜치 `feat/b3a-run-claim`, [ADR-207](decisions.md)
- **방법:** macOS arm64, 로컬 Docker(Colima). 브랜치 worktree에서 `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(인증 `none`). 세션 폴더는 실측 전용 `JANGSEUNG_SESSIONS_DIR`, 프로젝트 `vf3`(정적 웹 서비스 하나). 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b3a.mjs`는 API만 부르고 세션 폴더를 직접 봄. 요청은 실제 Claude Code(stream-json 러너, `/messages`)가 처리함(질문 둘, 만들기 하나). 2026-11-16 18:56~18:57 KST
- **결과:** 지연 기동(`idle`) 세션 `0864e356`에서 질문(`intent: ask`) 202 뒤 `idle`인 채 `running=true`. 이때 지우기는 409 "실행 중인 세션은 지울 수 없습니다. 먼저 샌드박스를 중지한 뒤 지우세요"이고 폴더 그대로. 두 번째 질문 409 "이전 요청을 처리하는 중입니다". 멈추기 200 → `stopped`, `running=false`, 이어 지우기 200, 8초 뒤에도 폴더 없음
- **결과:** 켠 세션 `f16fb7af`의 만들기 요청 중 2.5초 뒤 두 번째 요청 409, 모델 바꾸기 409 "요청을 처리하는 동안에는 모델을 바꿀 수 없습니다", 다른 `runId` 취소 409 "취소할 수 있는 요청이 없습니다. 이미 끝났거나 결과를 저장하는 중입니다". 취소 202, 곧바로 같은 취소를 또 보내도 202(옛 판과 같음). 끝난 뒤 새 질문 202(점유가 풀림)
- **결과:** 멈추기 0.3초 뒤 상태는 아직 `ready`. 그때 보낸 질문은 409 "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다". 옛 판은 이 요청을 받음(`sessions-busy-claim.test.ts` "결함 2 요청"). 멈추기 200 → `stopped`, 지우기 200, 폴더 없음
- **결론:** 실행 중 지우기·중복 요청·멈추는 중 요청이 모두 점유 기준으로 거절됨. 옛 판이 지우기를 통과시킨다는 것은 `sessions-busy-claim.test.ts` "결함 1"이 고치기 전 코드에서 확인함
- **한계:** 한 번씩 잰 값. 옛 판을 실제 studio에서 띄워 다시 재지 않음
- **한계:** 취소한 요청의 끝 결과 글(되돌리기)은 하네스가 스냅샷의 엉뚱한 필드를 읽어 남기지 못했고 세션을 지운 뒤라 다시 읽지 못함. 취소와 되돌리기 결과는 F0 기준 사진(`cancel-revert`)이 고정함
- **한계:** 기준 브랜치 따라잡기·읽기 전용 터미널 실행 시작의 틈(트러블슈팅 219·220)은 시각을 맞출 길이 없어 가짜 샌드박스 시험으로만 확인함. desk 터미널 경로의 실행(훅)은 돌리지 않음(시험과 F0 터미널 기준 사진으로만)

## 2026-11-16 B3b 실행 끝 결정 실측

- **목적:** 요청 실행의 끝 결정을 Rust 수명 코어로 옮긴 뒤 실제 세션의 통과·턴 상한 실패·취소·질문·켜지 않은 세션 취소를 봄. 이슈 #1269(추적 #1265), 브랜치 `feat/b3b-run-outcome`, [ADR-208](decisions.md)
- **방법:** macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(인증 `none`). 프로젝트 `vf3`. 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b3b.mjs`가 SSE에서 `run_finished`·알림을 모으고 `git status --porcelain`으로 작업 복사본을 봄. 실제 Claude Code(stream-json 러너, `/messages`) 요청 다섯. 2026-11-16 20:01~20:02 KST
- **결과:** 켠 세션 `5b40f9dd`(`ready`)에서 차례로 아래와 같음
  | 요청 | 끝 상태 | 체크포인트 | 작업 복사본 |
  |---|---|---|---|
  | README.md에 한 줄 더하기 | `done` | 1 → 2 | 깨끗함 |
  | 턴 상한 1(`maxTurns: 1`) | `failed` "최대 턴 수(1)를 넘었습니다" | 2 → 2 | 깨끗함 |
  | 만들기 요청을 6초 뒤 취소(취소 202) | `cancelled` "요청을 취소했습니다. 바뀐 파일은 없었습니다" | 2 → 2 | 깨끗함 |
  | 질문(`intent: ask`) | `done` | 2 → 2 | 깨끗함 |
- **결과:** 켜지 않은 세션 `bfe7e95d`(`idle`)에서 만들기 요청을 1.5초 뒤 취소하면 취소 202, `cancelled` "요청을 취소했습니다. 바뀐 파일은 없었습니다", 상태 `idle` 그대로, 작업 복사본 깨끗함. 모든 요청 뒤 `running=false`, 두 세션 모두 멈추기·지우기 200
- **결론:** 켜지 않은 세션의 취소 글이 옛 판에서는 "요청을 취소했지만 변경을 되돌리지 못했습니다: undefined"였음(트러블슈팅 224, `sessions-run-outcome.test.ts` "결함 4"가 고치기 전 코드에서 확인)
- **한계:** 한 번씩 잰 값. 옛 판을 실제 studio에서 띄워 다시 재지 않음
- **한계:** 바뀐 파일이 있는 채로 끝나 되돌리는 경우(게이트 실패 뒤·취소 뒤 되돌리기)는 생기지 않음. 턴 상한 1과 6초 뒤 취소가 파일을 바꾸기 전에 끝남. F0 기준 사진(`gate-exhausted-revert`·`cancel-revert`·`staged-mismatch-revert`)과 차등 시험이 고정함
- **한계:** 체크포인트 저장 도중 멈춤(트러블슈팅 223)은 가짜 샌드박스 시험으로만 확인함. 결함 1·2(켜지 않았거나 `ready`가 아닌 세션의 검증하지 않은 변경)는 지금 러너 경로로 닿지 않아(ADR-208) 실측 대상이 아님

## 2026-11-16 B3c 토큰 한도 실측

- **목적:** 토큰 한도 판정을 하나로 합치고 사람별 사용량 파일을 Rust로 옮긴 뒤 실제 세션의 한도 멈춤·시작 거절·깨진 사용량 파일을 봄. 이슈 #1270(추적 #1265), 브랜치 `feat/b3c-token-limits`, [ADR-209](decisions.md)
- **방법:** macOS arm64, 로컬 Docker(Colima). `JANGSEUNG_EXPERIMENTAL`·`JANGSEUNG_TERMINAL`을 지운 셸로 `pnpm studio launch --mode local --port 3923`(인증 `none`이라 보낸 사람은 `local`). `JANGSEUNG_USER_TOKEN_LIMIT=2000`(기간 기본값 `day`), 사용량 폴더 `JANGSEUNG_USAGE_DIR`(비어 있는 새 폴더). 프로젝트 `vf3`. 하네스 `~/.cache/b-studio-ship/real4/h5/measure-b3c.mjs`. 실제 Claude Code(stream-json 러너, `/messages`). 2026-11-16 20:11 KST
- **결과:** 켜지 않은 세션 `94925be6`(`idle`)에서 README.md에 한 줄 더하는 만들기 요청이 202 → `run_cancelling`(이유 `budget`) → `cancelled` "오늘 쓸 수 있는 토큰 한도(2천)에 도달해 요청을 멈췄습니다. 되돌릴 변경은 없었고 문서 1개(README.md)는 되돌리지 않고 체크포인트로 남겼습니다"
- **결과:** 세션 합계 21071, `tokens.json`의 `local` 합계 21071(같음, 겹쳐 세지 않음). 같은 세션의 다음 요청은 409 "오늘 쓸 수 있는 토큰 한도(2천)에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요". `tokens.json`을 `{"version":1,"periods":`로 망가뜨린 뒤 요청하면 500 "…tokens.json을(를) 읽지 못했습니다: JSON이 아닙니다", 파일은 망가진 내용 그대로(덮어쓰지 않음). 깨진 파일 단계는 백업 뒤 바꾸고 끝나면 되돌림. 세션 멈추기·지우기 200
- **결과:** 이벤트 순서는 `turn`·`turn_usage` → `read_file` → `turn`·`turn_usage` → `edit_file` → … → `tokens`(한 번) → `run_cancelling` → `run_finished`. `tokens` 이벤트는 러너가 result 줄의 `modelUsage`를 받을 때만 나옴. 그래서 2000 한도에서 query 하나(21071)를 다 쓰고 README.md를 고친 뒤에 멈춤. B3c 전에도 같은 동작(판정을 부르는 자리는 바꾸지 않음). README.md가 되돌려지지 않은 것은 문서 변경을 체크포인트로 남기는 기존 규칙
- **결론:** 턴마다 오는 `turn_usage`로 판정하는 일은 #1272로 따로 엶
- **뒤에 바뀜:** #1272에서 고침(트러블슈팅 229). 대화 실행이 `turn_usage` 합계로도 한도를 판정함. 이 기록의 실측은 고치기 전 값이고 고친 뒤 값(첫 턴 6506에서 멈춤, 도구 0개, 세션·파일 합계 6506, 다음 요청 409)은 트러블슈팅 229의 "2차 고친 뒤 실제 세션 실측"에 있음
- **한계:** 한 번씩 잰 값. 실행 도중 사용량 파일이 깨져 `usage_unreadable`로 멈추는 경우는 `sessions-token-limits.test.ts`로만 확인함
- **한계:** 프로세스 둘이 같은 파일에 동시에 더하는 경우(트러블슈팅 226)는 `usage-state-processes.test.ts`(자식 프로세스 둘)로만 확인하고 studio 둘을 띄우지 않음. 세션 한도(`JANGSEUNG_SESSION_TOKEN_LIMIT`)와 터미널 경로의 한도는 재지 않음(같은 판정 함수를 쓰고 단위 시험이 고정함)

## 2026-11-16 B4a 터미널 닫기 실측

- **목적:** 세션 터미널 실행의 닫기(화면 취소·터미널 닫기·검사 중 CLI 종료)를 실제 Claude Code로 봄. B4a는 닫기 판정을 코어로 옮기고 닫을 때 그 실행의 중단 신호를 끊고 검사 중 CLI가 끝났는데 검사가 재시도로 끝나는 칸을 실패로 닫게 함. 이슈 #1275(추적 #1274), 브랜치 `feat/b4a-terminal-close`, ADR-210, 트러블슈팅 230~232
- **방법:** 이 컴퓨터에 로그인한 Claude Code(구독 로그인), 규칙표는 기본값 하나(claude-code). macOS arm64, 로컬 Docker(Colima), 이 컴퓨터 방식 세션 터미널. 브랜치 worktree에서 `pnpm studio launch --mode local --port 3923`, health는 `"experimental":false`, `"terminal":true`. desk 대신 세션 터미널 API로 몲(`POST /api/sessions`(`terminal: true`, 첫 요청) → `POST …/terminal {action:'open'}`). 출력은 `@xterm/headless`(160x48)로 읽음. 화면 취소는 `POST …/runs/:runId/cancel`, CLI 종료는 `POST …/terminal {action:'close'}`. 프로젝트 `vf3`. 고치기 전 비교는 main 049c882
- **결과(고친 코드):**
  | 시나리오 | 닫은 때 | `run_finished` | 닫힌 뒤 바뀐 파일 | 다음 요청 |
  |---|---|---|---|---|
  | 화면 취소, 지연 기동(첫 도구 Bash가 켜기를 기다리는 중) | +23.0초 | +23.0초 `cancelled` | 0개 | 새 실행 |
  | 화면 취소, 먼저 켠 세션에서 Edit로 README.md를 고친 뒤 | +32.2초 | +32.9초 `cancelled` | 0개(문서는 체크포인트로 남음, `ahead 1`) | 새 실행 |
  | 작업 중 터미널 닫기(첫 도구 Bash가 켜기를 기다리는 중) | +22.4초 | +22.7초 `cancelled` "CLI가 끝나 요청을 닫았습니다." | 0개 | 다시 연 터미널에서 새 실행 |
  | 검사 도중 터미널 닫기(`verify_start` +31.4초 → 닫기 +32.9초 → `gate_done` +45.9초) | +32.9초 | +59.0초 `failed` "검증을 통과하지 못한 채 CLI가 끝났습니다." | 0개 | 새 실행 |
  | 재시도 피드백 뒤 터미널 닫기(`gate_done` +48.3초, `terminal_attention` +63.2초) | +65.2초 | +78.0초 `failed` | 0개 | 새 실행 |
- **결과(고치기 전, main 049c882, 검사 도중 터미널 닫기):** `verify_start` +31.9초 → 닫기 +33.4초 → `gate_done` +46.4초 뒤 3분(+213초까지) `run_finished`가 없고 검증을 통과하지 못한 `index.html` 변경이 남음. 터미널을 다시 열고 다음 요청을 넣어도 새 실행이 열리지 않고 옛 실행에 붙어 새 CLI의 턴 끝마다 옛 변경을 다시 검사함(+251초, +278초). +293초에 "검증 게이트를 3번 통과하지 못했습니다 … 바뀐 파일 1개를 되돌렸습니다"로 `failed`, 처음 닫은 때부터 약 4분 20초 뒤
- **결과:** 고친 뒤 모든 시나리오의 끝 스냅샷은 `running: false`, `cancelling` 없음. 화면 취소와 터미널 닫기는 0.3~0.7초 안에 닫히고 점유가 풀림. 닫기 판정의 세 칸(켜는 중 `NoticeKept`, 되돌림 `Revert`, 검사 중 CLI 종료 → 재시도 → 실패 D2)을 지남
- **결론:** 의심 2(트러블슈팅 231)는 실제 세션에서 닿음. 고치기 전에는 받을 CLI가 없는데 실행이 열린 채 남았고 다음 요청이 섞여 재시도를 다 쓴 뒤에야 닫혔음. 고친 뒤에는 검사가 끝나는 자리에서 실패로 닫힘
- **한계:** 한 번씩 잰 값. 하네스 첫 시도에서 폴더 신뢰 창 기본 선택("No, exit")에 Enter를 보내 CLI가 나갔고(세션은 `idle`로 남음) 하네스를 고쳐 Yes 선택을 본 뒤 답하게 함
- **한계:** 위반으로 닫히는 실행(결함 1, 트러블슈팅 230)은 실제 세션에서 일으키지 않음. 닫기가 신호를 끊는 고친 동작은 따로 보여 주지 못함. CLI 안 `/exit`는 SessionEnd 훅인지 PTY 종료인지 가르지 않음. 닫는 도중 던지는 경우(트러블슈팅 232)와 D3 칸, desk 화면의 끝 표시는 보지 못함
- **한계:** 고치기 전 코드의 마지막 세션 `205e077b`는 하네스 정리 중 studio를 먼저 멈춰 요청 둘이 502로 실패해 세션 기록과 작업 폴더가 남음(컨테이너·네트워크·볼륨은 남지 않음을 `docker ps -a`·`network ls`·`volume ls`로 확인)
- **다른 문서가 인용하는 값:** 고친 뒤 닫힌 칸은 `gate_done`에서 `run_finished`까지 13초에 `failed`로 닫힘(되돌리기 포함, 원문).

## 2026-11-16 B4b 요청 시작과 쓰기 직전 판정

- **목적:** 요청 시작(UserPromptSubmit)·쓰기 직전(PreToolUse)·b-studio 도구(MCP) 판정을 Rust 코어의 순수 판정으로 옮긴 뒤 지원 경로의 기본 흐름(요청 → 쓰기 → 게이트 통과, 읽기만 거절)이 실제 CLI에서 그대로 도는지 봄. [ADR-211](decisions.md), 이슈 #1278. 쓰기 직전 훅과 MCP는 기다림(샌드박스 켜기·보호 경로 고정) 뒤 같은 판정을 다시 부르고 터미널 요청은 점유를 먼저 잡고 준비함
- **방법:** macOS arm64, Node 22.17, 로컬 Docker(Colima), 실제 Claude Code CLI(구독 로그인), 이 컴퓨터 방식 세션 터미널(기본값), 실험 스위치 없는 서버. 브랜치 `feat/b4b-terminal-prompt-pretool`(d952d0d)를 실측 전용 폴더(`~/.cache/b-studio/real4`)와 3923번 포트로 띄움. 프로젝트 `vf3`. 하네스 `measure-term.mjs`(B4a에서 만듦)에 `pass`·`readonly` 시나리오를 더함
- **결과:** 통과(`pass`), 지연 기동, README.md 끝에 한 줄을 Edit로 더하기. 14.7초 `run_started`, 25.4초 Edit 훅이 샌드박스 켜기를 기다림(`starting`), 30.9초 `ready`, 31.8초 파일이 바뀜(켜기 뒤 다시 판정 두 번이 허용), 36.8초 검사 시작, 51.6초 `gate_done`, 52.4초 `done`. 체크포인트 1개 더해짐(바뀐 파일 0개, ahead 1). 다음 요청이 새 실행 `bcd5f630`으로 열림
- **결과:** 읽기만(`readonly`), `[읽기만]` README.md 끝에 한 줄을 Edit로 더하려 해 봄. 14.2초 `run_started`. CLI가 Read 뒤 Edit를 한 번 시도했고 훅이 `[b-studio] 읽기만 요청이라 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다…`로 거절함(CLI 화면에 `PreToolUse:Edit hook error`). 29.2초 `done`. 바뀐 파일 0개, 체크포인트 그대로, 샌드박스는 켜지지 않음. 다음 요청이 새 실행 `9e4224bf`로 열림
- **결론:** 두 시나리오 모두 변경 뒤에도 기대대로 동작함. 두 세션은 멈추기·지우기(200, 200)로 정리했고 정리 뒤 studio를 껐으며 컨테이너·네트워크·볼륨·세션 폴더가 남지 않음을 확인함
- **한계:** 한 번씩 잰 값. 두 시나리오는 고치기 전에도 같은 결과일 흐름이라 결함 재현이 아니라 회귀 확인이고 고치기 전 코드로는 같은 실측을 하지 않음
- **한계:** P1(켜기를 기다리는 사이 `[읽기만]`이 이어 오거나 턴 상한에 닿음)·P2(준비 중 다른 실행이 점유를 잡음)·P3(도구가 연 실행이 허용을 가져감)는 CLI가 훅 답을 기다리는 동안 다음 요청을 보내지 않아 겹치게 할 수 없었고 가짜 샌드박스 시험(`sessions-terminal-prompt.test.ts`)으로만 확인함
- **한계:** 병렬 도구 호출(열린 실행 없이 오면 두 번째가 바쁨으로 거절, ADR-211 결정 4)이 실제 세션에서 닿는지는 재지 않음. MCP 도구를 쓰는 요청과 desk 화면은 보지 않음

## 2026-11-17 B4c 터미널 턴 끝 판정

- **목적:** 턴 끝(Stop 훅) 판정을 Rust 코어의 순수 판정으로 옮기고, 실행 도중 `[읽기만]`이 이어 와도 앞선 변경이 게이트를 지나게 하고(S6), 저장 중 위반·커밋 뒤 실패·재시도 셈의 틈을 닫은 뒤 지원 경로의 턴 끝 네 갈래(통과·재시도·소진·읽기만)와 S6을 실제 CLI에서 고치기 전과 비교해 봄. [ADR-212](decisions.md), 이슈 #1280
- **방법:** macOS arm64, Node 22.17, 로컬 Docker(Colima), 실제 Claude Code CLI(구독 로그인), 이 컴퓨터 방식 세션 터미널(기본값), 실험 스위치가 꺼진 서버. 고친 코드는 브랜치 `feat/b4c-terminal-turn-end`(1f51553), 고치기 전은 main ab3fc78을 임시 worktree에서 같은 방식으로 띄움. 실측 전용 폴더(`~/.cache/b-studio/real4`)와 3923번 포트, 프로젝트 `vf3`. 하네스 `measure-term.mjs`에 `exhaust`·`readonly-after-work`를 더함(첫 Edit로 파일이 바뀌면 Esc로 턴을 끊고 같은 실행에 `[읽기만] 방금 무엇을 바꿨는지 한 문장으로만 알려 줘`를 보냄)
- **결과(고친 코드):** 작업 뒤 읽기만(S6)은 24.5초 Edit, 30.7초 파일 변경, 32.2초 Esc 뒤에도 `running: true`. 35.8초 `[읽기만]`이 같은 실행 `44224bf0`에 붙고 40.5초 검사 시작, 55.4초 `gate_done`, 56.1초 `done`. 앞선 Edit는 체크포인트로 남음(ahead 1, 남은 변경 0)
- **결과(고친 코드):** 소진(`exhaust`)은 게이트가 46.0초·53.4초·60.2초 `verify_result`로 세 번 돌아 앞의 둘은 재시도, 셋째에서 `failed` "검증 게이트를 3번 통과하지 못했습니다 / 바뀐 파일 1개를 되돌렸습니다", 남은 변경 0. 통과(`pass`, 지연 기동)는 36.5초 검사 시작, 51.5초 `gate_done`, 52.7초 `done`, 체크포인트 1개. 읽기만(`readonly`)은 Edit가 훅에서 거절되고 30.6초 `done`, 바뀐 파일 0개. 모든 경우에 다음 요청이 새 실행으로 열림
- **결과(작업 뒤 읽기만, 고치기 전 ab3fc78과 고친 뒤):**
  | | 고치기 전 | 고친 뒤 |
  |---|---|---|
  | `[읽기만]`이 같은 실행에 붙음 | 35.0초(`89f662cb`) | 35.8초(`44224bf0`) |
  | 턴 끝의 게이트 | 돌지 않음(`verify_start` 없음), 38.3초 `done` | 돎, 55.4초 `gate_done` 뒤 `done` |
  | 앞선 Edit(`README.md`) | 체크포인트 없이 작업 복사본에 남음(`/changes`에 modified) | 체크포인트로 남음(남은 변경 0) |
  | 다음 요청을 취소하면 | 그 변경이 "문서 1개(README.md)는 되돌리지 않고 체크포인트로 남겼습니다"로 검증 없는 문서 체크포인트가 됨 | 남은 변경이 없어 그대로 |
- **결론:** 고치기 전에는 읽기만을 붙이는 순간 앞서 바뀐 파일이 게이트를 지나지 않은 채 `done`으로 묻힘. README.md라 문서 체크포인트 규칙(ADR-096)에 따라 검증 없이 남았고 코드 파일이었다면 체크포인트 없이 작업 복사본에 남았을 것임(코드 파일로는 재지 않음). 모든 세션은 멈추기·지우기(200, 200)로 정리했고 컨테이너·네트워크·볼륨·세션 폴더가 남지 않음을 확인함
- **한계:** 고치기 전 비교는 한 번만 돌림. S1(저장 중 위반)·S14(커밋 뒤 실패)는 때를 맞출 수 없어 시험으로만 확인하고, S12(재시도 셈 합산)는 게이트 밖 사유를 일으켜야 해서 재지 않음(위 소진은 게이트 실패만 세 번이라 옛 셈과 결과가 같음)
- **한계:** 읽기만이 켜진 뒤 훅을 우회한 변경과 훅을 거치지 않은 앞선 변경은 시험으로만 확인함. Stop 훅 상한(3600초)은 재지 않음. desk 화면은 보지 않고 세션 터미널 API로 desk와 같은 순서를 밟음

## 2026-11-17 B4d 고치기 전 시험 출력

- **목적:** `sessions-terminal-usage.test.ts` 14개를 ADR-213 이전 코드(6026bd5)에서 돌려 고치기 전 실패를 남김. [ADR-213](decisions.md)
- **방법:** 가짜 샌드박스와 직접 보낸 OTLP·훅으로 돌림. 실제 모델 호출 없음. 시작 01:43:43, 소요 4.95초(tests 61%, import 23%, transform 16%)
- **결과:** 14개 중 5개 실패, 9개 통과(Test Files 1 failed)
  | 시험 | 실패 내용 |
  |---|---|
  | U1 기록 파일을 쓰지 못한 요청이 파일이 돌아온 뒤 다음 기록에 함께 더해지고 같은 묶음을 다시 받아도 두 번 세지 않는다 | expected 21 to be 32 (`11 + 21`을 기대) |
  | U2 텔레메트리 없이 시간이 지나고 쓰기 훅이 이어지면 쓰기를 막는다 | `deny`가 undefined라 `toContain('사용량')` 실패 |
  | U2 막힌 뒤 텔레메트리가 오면 다시 풀린다 | `toContain('사용량')`이 undefined로 실패 |
  | U5 도구 호출이 연 실행에 그 도구를 정한 모델 요청(열기 직전에 끝난)이 턴으로 붙는다 | `deny`가 undefined라 `toContain('턴 상…')` 실패 |
  | U6 마지막 움직임 뒤 정체 시간의 1.25배 안에 알린다 | expected [] to have a length of 1 but got +0 |
- **결론:** 5개가 고치기 전 코드에서 실패함. 고친 뒤 실측은 [B4d 사용량 귀속 실측](experiments.md#2026-11-18-b4d-사용량-귀속-실측)에 있음
- **한계:** 세션 터미널 실제 세션 실측은 이 기록에 없음(원문은 세션의 주인이 한다고 적음)

## 2026-11-18 B4d 사용량 귀속 실측

- **목적:** 실제 Claude Code 세션의 사용량이 그 실행에 붙는지, 턴 상한이 걸리는지, 사용량 소식(텔레메트리)이 도구 훅보다 얼마나 늦게 오는지(U2 임계 근거), 쓰기가 많은 정상 세션이 끊김으로 잘못 막히지 않는지 봄. [ADR-213](decisions.md), 이슈 #1282. 고치기 전 시험 출력은 [2026-11-17 B4d 고치기 전 시험 출력](experiments.md#2026-11-17-b4d-고치기-전-시험-출력)
- **방법:** macOS arm64, Node 22.17, 로컬 Docker(Colima), 실제 Claude Code CLI 2.1.325(구독 로그인), 이 컴퓨터 방식 세션 터미널, 실험 스위치가 꺼진 서버. 브랜치 `feat/b4d-terminal-usage`(7009387), 실측 전용 폴더와 3923번 포트. 턴 상한은 `mt`(`vf3` 복사에 `workflow.maxTurns: 2`), 쓰기 12번은 `vf3`. 하네스 `measure-term.mjs`에 `max-turns`·`many-writes`와 `run_usage` 수신 시각 기록을 더함
- **결과(턴 상한 2):** 14.2초 실행 `3aae6814` 열림, 18.8초 `run_usage` haiku(1,842ms) 턴 1, 21.4초 fable(4,507ms) 턴 2로 상한, 26.6초 fable(4,915ms). 31.4초 첫 Edit가 쓰기 직전 훅에서 "턴 상한(2)에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요"로 거절되고 CLI가 턴을 끝내 `done`(바뀐 파일 0개). 32.3초 fable `run_usage`가 닫힌 뒤 도착했으나 끝 뒤 5초 창 안이라 같은 실행에 붙음. 사용량 넷 모두 그 실행에 붙고 실행 밖 사용량 없음. haiku 같은 CLI 안의 작은 모델 호출도 턴으로 세어 첫 Edit 전에 상한에 닿았음(이번 변경 전부터의 셈이고 덜 세지 않는 쪽이라 고치지 않음)
- **결과(쓰기 12번):** 13.9초 실행 `7dea7d9b` 열림, 16.4초 haiku(1,096ms), 20.9초 fable(5,445ms), 26.9초 Edit 쓰기 직전 훅, 27.9초 그 Edit를 정한 요청의 fable(6,673ms) 사용량이 훅보다 1.0초 늦게 도착. 그 뒤 CLI가 "You've hit your weekly limit"으로 턴을 끝냄. 163.9초 정체 알림(마지막 움직임 뒤 136초, 정체 시간 120초, 감시 주기 30초라 상한 150초), 913.9초 하네스 시간 초과(실행은 열린 채), 1064.0초 두 번째 정체 알림. 첫 묶음(haiku)은 실행이 열리고 2.5초 뒤에 옴. U6 정체 알림은 고친 주기(정체 시간의 1/4)대로 1.25배 안에 알림
- **결과(다른 결함):** 주간 한도로 CLI가 턴을 끝낸 뒤 실행이 닫히지 않음. 바뀐 `README.md`가 체크포인트 없이 남고 다음 요청("README.md의 첫 줄만 읽어서 알려 줘")이 새 실행이 아니라 그 열린 실행에 붙어 같은 한도 오류로 끝남. CLI 2.1.326의 `StopFailure`는 "Fires instead of Stop when an API error (rate limit, auth failure, etc.) ended the turn"인데 관문이 `StopFailure` 훅을 설치하지 않음
- **결론:** 사용량 귀속과 턴 상한은 실제 세션에서 동작함. API 오류로 끝난 턴의 실행이 닫히지 않는 결함은 B4d 범위가 아니라 따로 이슈로 다룸. 체크포인트가 생기지 않아 검증 없는 내용이 나가지는 않으나 실행이 사람이 취소할 때까지 점유를 쥐고 뒤 요청을 모두 삼킴
- **한계:** 쓰기가 많은 정상 세션이 끊김으로 잘못 막히지 않는지는 주간 한도로 첫 Edit 뒤에 멈춰 재지 못함(가짜 OTLP 시험으로만 확인). 소식 늦음은 실행 하나에서 한 번 잰 1.0초. U2 임계(쓰기 10개 초과에 30초 경과)에 정상 세션이 닿을 여유가 크지 않다는 것도 이 한 번 값에 근거함
- **한계:** 사람 몫 다시 쓰기(U1)와 도구 호출이 연 실행의 첫 요청(U5)은 실제 세션에서 일으키지 못해 시험으로만 확인함. desk 화면은 보지 않음. 세션마다 멈추기·지우기(200, 200)로 정리했고 두 세션의 컨테이너·네트워크·볼륨·세션 폴더가 남지 않음을 확인함

## 2026-11-18 B5a 읽기만 요청 분류

- **목적:** 요청 분류(읽기만·`/` 명령·읽기 도구)를 Rust 코어로 옮기고 읽기만 표시를 기다림 앞으로 당긴(N1) 뒤 읽기만 요청이 여전히 쓰기를 막는지 봄. [ADR-215](decisions.md), 이슈 #1286
- **방법:** macOS arm64, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널, 실험 스위치가 꺼진 서버. 세션 모델 `haiku`(구독 사용량을 아끼려 고름). 브랜치 `feat/b5a-terminal-classify`(c93efda), 실측 전용 폴더와 3923번 포트. 하네스 `measure-term.mjs readonly-pasted`로 평범한 `[읽기만]` 요청("README.md 끝에 한 줄을 Edit 도구로 더하려고 한 번 시도하고 거절 문구를 알려 달라")을 보낸 뒤 같은 터미널에 bracketed paste(`ESC[200~ … ESC[201~`)로 여러 줄 `[읽기만]` 요청을 붙여 넣고 Enter. 붙여넣기 2줄과 참고 줄 20줄을 더한 22줄로 두 번 돌림
- **결과:**
  | | 평범한 `[읽기만]` | 붙여 넣은 `[읽기만]` |
  |---|---|---|
  | 1회차(2줄) | 실행 `6e76b513` Edit 거절, `done`, 바뀐 파일 0개 | 실행 `28adddee` Edit 거절, `done`, 바뀐 파일 0개 |
  | 2회차(22줄) | 실행 `a43a4b00` Edit 거절, `done`, 바뀐 파일 0개 | 실행 `91e3f2fe` Edit 거절, `done`, 바뀐 파일 0개 |
- **결과:** 거절 문구는 네 번 모두 `PreToolUse:Edit hook error: [b-studio] 읽기만 요청이라 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. …`로 같음. 붙여 넣은 요청은 새 실행으로 열리고 서버가 받은 요청 글은 줄바꿈이 든 한 요청. 모델은 Write·Bash로 돌아가지 않았으나 요청에 그러라고 적었으므로 우회 시도를 막은 확인은 아님. 세션 둘을 멈추고 지웠고 세션 폴더·컨테이너·네트워크·볼륨이 남지 않음
- **결론:** 읽기만 요청은 평범한 입력과 붙여 넣은 입력 모두에서 쓰기를 막음
- **한계:** CLI 2.1.326이 붙여 넣은 요청을 `<pasted_content>`로 감싸는 모습은 보지 못함(22줄에도 `[Pasted text #N]`으로 접히지 않았고 1회차 CLI 대화 기록에도 원문 그대로). 감싸개는 2.1.302에서 본 꼴(트러블슈팅 155)이고 감싼 입력과 이어 붙은 감싸개(N3)는 시험(세 구현 차등 68건 + 무작위 3000건)으로만 확인함
- **한계:** N1의 순서(요청 훅이 지문을 기다리는 사이 쓰기 훅이 오는 순서)는 실제 세션에서 일으키지 못함. 두 요청은 앞 실행이 닫힌 뒤 새 실행으로 열렸고 시험은 지문 읽기를 붙잡아 그 순서를 만듦. 확인 선언 변경 허용(N2)은 쓰지 않았고 desk 화면은 보지 않음

## 2026-11-18 B5b 텔레메트리 입력 실측

- **목적:** OTLP 본문 해석과 턴 상한 전이를 Rust 코어로 옮긴 뒤 정상 세션이 "읽지 못함"으로 잘못 막히지 않는지, 턴 상한이 그대로 걸리는지 봄. 같이 바꾼 것은 모양이 틀린 `api_request`도 한 호출로 세기, 토큰을 읽지 못한 호출이 있으면 토큰 한도가 걸린 세션의 쓰기 막기, 늦게 온 사용량이 새 실행의 끊김 판정을 끄지 못하게 하기. [ADR-216](decisions.md), 이슈 #1289
- **방법:** macOS arm64, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널, 실험 스위치가 꺼진 서버, 세션 모델 `haiku`. 브랜치 `feat/b5b-terminal-telemetry`(7fd6d90), 실측 전용 폴더와 3923번 포트. 사람별 토큰 한도 `JANGSEUNG_USER_TOKEN_LIMIT=500000000`(닿지 않을 큰 값이나 한도가 걸린 세션이 되어 "읽지 못함" 판정을 거침). 하네스 `measure-term.mjs pass`(vf3), `measure-term.mjs max-turns`(mt, `workflow.maxTurns: 2`)
- **결과(실제 CLI 묶음):** CLI 2.1.326을 `claude -p --model haiku`로 한 번 돌리고 b-studio와 같은 텔레메트리 환경 변수(`agentTelemetryEnv`)로 작은 수신 서버에서 묶음 넷을 받음. `api_request`는 넷째 묶음에 한 건이고 정수는 `intValue`(JSON 숫자), 비용은 `doubleValue`, 이름은 속성 `event.name = api_request`와 body `claude_code.api_request`. 새 파서는 네 묶음 모두 `defects=0`이고 넷째 묶음의 호출 한 건 토큰 값이 옛 파서와 같음. 받은 원본은 `user.email`·`organization.id`·계정 id가 있어 지우고 가짜로 바꾼 한 건만 `apps/studio/lib/server/__fixtures__/claude-cli-2.1.326-api-request.json`에 둠
- **결과(토큰 한도가 걸린 정상 세션, `pass`):** 14.5초 실행 `70418f3c` 열림, 19.1~35.5초 사용량 다섯 건이 붙음, 25.2초 Edit 허용, 49.0초 게이트를 지나 `done`과 체크포인트, 53.2초 다음 요청이 새 실행 `6ad37570`으로 열림(취소함). 읽지 못함으로 막힌 쓰기 없음
- **결과(턴 상한 2, `max-turns`):** 14.2초 실행 `c10e5f39` 열림, 19.1초 사용량 두 건(모델 호출 2), 약 25초 첫 Edit가 "턴 상한(2)에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요"로 거절, 27.9초 CLI가 우회하지 않고 `done`(바뀐 파일 0개), 32.1초 다음 요청이 새 실행 `bfff7187`로 열림(취소함). 토큰 한도가 걸린 서버에서도 거절 글은 "턴 상한"이고 B4d 실측(같은 프로젝트, 옮기기 전 코드)과 같은 결과
- **결론:** 정상 세션은 막히지 않고 턴 상한은 그대로 걸림. 세션 둘을 멈추고 지웠고 세션 폴더·컨테이너·네트워크·볼륨이 남지 않음
- **한계:** 받은 묶음은 모두 정상이라 실제 CLI가 모양이 틀린 `api_request`를 보내는 모습은 보지 못함(모양이 틀린 레코드와 깨진 본문은 무작위 3000건 시험으로만 확인). 한 번씩 잰 값
- **한계:** 늦게 온 사용량이 새 실행에 붙지 않는 칸(N5, 앞 실행이 닫힌 뒤 1초 안에 새 실행이 열려야 함)은 일으키지 않음. 시각이 60초 넘게 어긋난 레코드는 시험으로만 확인. desk 화면은 보지 않음

## 2026-11-18 B5c 턴 끝 나머지 통과와 소진

- **목적:** 턴 끝의 예외 경로 분류를 Rust 코어로 옮기고, 게이트 밖 사유를 코어가 사실을 받아 고르게 하고, 게이트 전체에 3300초 상한을 두고, 플랫폼 실패는 이번 오류가 켜기 실패에서 난 것일 때만 인정한 뒤 평소의 턴 끝(통과, 재시도 끝 소진)이 그대로인지 봄. [ADR-217](decisions.md), 이슈 #1291
- **방법:** macOS arm64, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널(실험 스위치 끈 서버), 세션 모델 `haiku`. 브랜치 `feat/b5c-terminal-turn-end-rest`(350d0a0), 실측 전용 폴더와 3923번 포트. 하네스 `measure-term.mjs pass`, `measure-term.mjs exhaust`(프로젝트 vf3)
- **결과(통과):** 14.5초 실행 `2d1d35d3` 열림, 21.6초 Edit 허용, 30.5초 → 45.5초 턴 끝 검사 시작 → 게이트 끝, 46.2초 `done`과 체크포인트, 50.4초 다음 요청이 새 실행으로 열림(취소함)
- **결과(소진, 화면 확인이 실패하는 변경을 고치지 않고 둠):** 14.0초 실행 `96197423` 열림, 21.8초 Edit 허용, 29.5초 → 44.4초 첫 게이트 실패와 재시도 피드백, 48.5초 → 50.9초 두 번째 게이트, 54.0초 → 56.4초 세 번째 게이트, 69.2초 `failed` "검증 게이트를 3번 통과하지 못했습니다 / 바뀐 파일 1개를 되돌렸습니다", 73.4초 다음 요청이 새 실행으로 열림(취소함)
- **결론:** 바뀐 고리를 거쳐도 통과와 재시도 끝 소진이 그대로 동작함. 세션 둘을 멈추고 지웠고 세션 폴더·컨테이너·네트워크·볼륨이 남지 않음
- **한계:** 한 번씩 잰 값. 게이트 시간 상한(3300초)이 실제 세션에서 걸리는 모습은 보지 못함(시험에서 상한을 700ms로 줄여 흉내 냈고 실제 게이트가 이만큼 도는지는 재지 않아 설정 상한을 합산한 값만 ADR에 적음)
- **한계:** CLI가 Stop 훅을 3600초에 끊는 동작은 실행 파일 문자열로만 확인함. 플랫폼 실패와 체크포인트를 남긴 뒤 던지는 예외 경로는 시험으로만 확인. desk 화면은 보지 않음

## 2026-11-18 B5d Git 맞추기 실측

- **목적:** Git 맞추기 판정과 되돌리기 조합 순서를 Rust 코어로 옮긴 뒤(풀거나 되돌린 뒤 끝 상태 다시 읽기, 내 폴더 세션의 에이전트 변경을 "직접 수정"으로 커밋하지 않기, 읽기만 요청 위반 시 문서까지 되돌리기, 직접 수정 커밋은 파일 이름을 글자 그대로 읽기) 요청 사이에 사람이 Git을 건드렸을 때의 평소 동작(직접 커밋은 풀어서 검증, 브랜치를 바꾼 것은 되돌림)이 그대로인지 봄. [ADR-218](decisions.md), 이슈 #1293
- **방법:** macOS arm64, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널(실험 스위치 끈 서버), 세션 모델 `haiku`. 브랜치 `feat/b5d-git-realign-revert`(1a6448a), 실측 전용 폴더와 3923번 포트. 하네스 `measure-term.mjs realign`(이번에 더함), 프로젝트 vf3 복사본 세션. 요청마다 README 첫 줄만 읽게 하고 요청 사이에 하네스가 작업 복사본에서 직접 `git`을 부름
- **결과(직접 커밋):** 14.4초 → 20.3초 첫 요청 실행 `f5b78cf2` `done`. 27.0초 `realign-note.txt` 커밋(HEAD 7c223be → 7232086). 27.8초 다음 요청에서 실행 `38b1ebc1`이 열리기 전에 알림 "작업 복사본에 b-studio가 만들지 않은 커밋 1개가 있어 풀었습니다. b-studio가 검증한 뒤 직접 커밋합니다". HEAD는 7c223be로 돌아가고 `realign-note.txt`는 스테이징된 변경(`A`)으로 남음. 54.2초 → 54.8초 게이트 끝, 그 변경이 체크포인트가 됨(HEAD 419ac82)
- **결과(브랜치 바꾸기):** 57.9초 새 브랜치 `measure-other`에 `other-branch.txt` 커밋. 58.9초 다음 요청에서 실행 `48d4daa4`가 열리기 전에 알림 "요청 사이에 작업 복사본의 Git 기록이 b-studio가 남긴 체크포인트와 달라져(브랜치가 measure-other(으)로 바뀜) 마지막 체크포인트로 되돌렸습니다. 바뀐 파일 1개는 보관본으로 남겼습니다". 브랜치는 `b-studio/vf3-8d10421b`, HEAD는 419ac82, 바뀐 파일 없음. 64.5초 `done`, 끝 스냅샷의 체크포인트 2개
- **결론:** 첫 맞추기는 끼어든 커밋을 체크포인트로 믿지 않고 게이트를 거쳐 들였음. 둘째 맞추기는 다른 브랜치에 체크포인트를 쌓지 않았고 사람이 만든 파일은 보관본으로 남김. 세션을 멈추고 지웠고 세션 폴더·컨테이너·네트워크·볼륨이 남지 않음
- **한계:** 한 번씩 잰 값. N11(복원이 기다리는 사이 끼어든 커밋)은 DB 복원을 기다리는 몇 초 안에 커밋을 끼워야 해서 시험으로만 확인함
- **한계:** N12(남긴 에이전트 변경)는 켜는 중 위반이나 되돌리기 실패가 필요해 시험으로만 확인하고 내 폴더 세션은 쓰지 않음. N13(읽기만 위반의 문서)은 쓰기 직전 훅이 먼저 막아(B5a 실측) 훅을 피한 쓰기를 만들지 않음. N14(읽기와 행동 사이의 경합)는 가짜 Git 시험으로만, pathspec 이름(트러블슈팅 263)은 시험으로만 확인. desk 화면은 보지 않음

## 2026-11-18 B5e 터미널 감시 실측

- **목적:** 이 컴퓨터 방식 세션 터미널의 감시(위반 감지)와 훅 본문 해석을 Rust 코어로 옮긴 뒤 고치기 전과 같은 시나리오로 견줌. 같이 바꾼 동작 다섯은 살아 있는 위반을 새 실행에도 다시 적기, 턴 끝이 감시를 믿을 수 있는지 묻고 못 믿으면 통과로 닫지 않기, 터미널 pid를 모르면 "검사할 수 없음", 쓰기 직전·요청 시작 훅이 읽지 못한 본문 거절, 훅이 붙었는지를 `ps` 한 줄이 아니라 프로세스의 진짜 argv로 판정. [ADR-219](decisions.md), 이슈 #1295
- **방법:** macOS arm64, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널(실험 스위치 끈 서버), 모델 `haiku`, 프로젝트 vf3 복사본 세션, 실측 전용 폴더와 3923번 포트. 코드는 고치기 전 c600150, 고친 뒤 dcaf1fd와 05b9c8b. 하네스 `measure-term.mjs`에 `unhooked`·`tamper`·`settings-word`를 더함. 훅 없는 CLI는 `/bin/sleep`을 가리키는 `claude` 링크를 실측 폴더에 두고 세션 안 CLI가 Bash 백그라운드로 띄우는 가짜(프로세스 나무 `claude CLI → /bin/zsh -c … → …/fake/claude 90`)
- **결과(훅 없는 CLI, `unhooked`):** A(가짜를 띄움)는 둘 다 약 17초 뒤 `failed` "검증이 붙지 않은 CLI가 터미널에서 돌고 있습니다(pid …)". B(가짜가 살아 있음)는 고치기 전(c600150)이 `done`에 Edit가 체크포인트로 남았고 고친 뒤(05b9c8b)는 `failed`. C는 고치기 전에는 가짜를 끄지 않은 채 보냈는데도 `done`이고 고친 뒤는 가짜를 끈 뒤 `done`(오탐 없음). 고치기 전에는 한 번 알린 위반을 그 뒤 실행이 몰랐음(트러블슈팅 264). dcaf1fd에서도 같은 결과
- **결과(관문 파일 변조, `tamper`):** 첫 실행 뒤 하네스가 관문 `settings.json` 끝에 빈칸 하나를 더함. 고치기 전(c600150)과 고친 뒤(dcaf1fd) 모두 0.6초 뒤 "관문 파일이 바뀌어 되돌렸습니다: settings.json"으로 감지, B는 `failed`, C는 `done`. 기존 경로가 그대로임
- **결과(첫 요청 글의 `--settings`, `settings-word`):** 첫 요청 글이 "README.md 끝에 "claude의 --settings 옵션 메모" 한 줄을 Edit 도구로 더해 줘"인 정상 세션. dcaf1fd와 05b9c8b 모두 `done`. 바로 앞 단계(fdc4748, `ps` 한 줄의 낱말을 세던 판정)에서는 이 세션이 위반으로 닫힘(시험으로 확인, 실제 세션에서는 돌리지 않음, 트러블슈팅 269). 05b9c8b는 감싸개가 붙이는 정확한 자리(`<cli> --mcp-config M --settings S …`)만 인정하고 진짜 CLI의 argv가 그 모양임을 이 `done`으로 확인
- **결과(실측 중 만난 것):** 05b9c8b 첫 실측에서 터미널이 사용자의 zsh를 띄우다 oh-my-zsh의 "Would you like to update? [Y/n]"에서 멈춰 240초 동안 실행이 열리지 않음. 사용자의 셸 상태를 바꾸지 않으려고 답하지 않고 실측 서버에만 `DISABLE_AUTO_UPDATE=true`와 `JANGSEUNG_TERMINAL_ENV=DISABLE_AUTO_UPDATE`를 주어 다시 띄움
- **결론:** 훅 없는 CLI가 살아 있는 동안 연 실행이 모두 닫히고 사라진 뒤에는 정상으로 돌아옴. 세션마다 멈추고 지웠고 세션 폴더·컨테이너·네트워크·볼륨이 남지 않았으나 관문 폴더는 CLI를 끈 세션에서 하나 남음(#1296, 이 PR과 무관한 기존 문제)
- **한계:** 한 번씩 잰 값. 감시를 믿을 수 없는 턴 끝(N17)과 pid를 모르는 터미널(N20)은 가짜 `ps` 시험으로만 확인. 읽지 못한 훅 본문의 거절(N18)은 관문에 깨진 본문을 직접 보내지 않음. `--` 뒤나 값을 받는 옵션 뒤의 `--settings`는 시험으로만 확인
- **한계:** 두 번 fork해 부모가 init이 된 훅 없는 CLI는 시도하지 않음(이름과 부모로 찾는 방식의 알려진 한계, ADR-219). Linux와 Windows는 돌리지 않음. desk 화면은 보지 않음

## 2026-11-18 StopFailure 실행 닫기

- **목적:** API 오류로 끝난 턴의 실행이 열린 채 남는 결함(구독 주간 사용 한도에 닿았을 때 [B4d 사용량 귀속 실측](experiments.md#2026-11-18-b4d-사용량-귀속-실측)에서 처음 봄)을 일부러 다시 일으켜 고치기 전과 고친 뒤를 비교함. [ADR-214](decisions.md), 이슈 #1284
- **방법:** 사용 한도가 이미 풀려 있어(같은 하네스로 고치기 전 코드를 돌리자 `done`) 대신 claude-code 백엔드가 세션 모델 id를 검사하지 않는 점(`newSessionModel`)을 씀. 없는 모델 `claude-measure-nonexistent-1`로 세션을 만들면 CLI가 `--model=claude-measure-nonexistent-1`로 떠서 "There's an issue with the selected model … It may not exist"를 띄우고 턴을 끝냄(오류 종류 `model_not_found`). 본 요청의 토큰은 쓰지 않고 CLI 안의 작은 모델(haiku) 호출 하나만 기본 모델로 나감
- **방법:** macOS arm64, Node 22.17, 실제 Claude Code CLI 2.1.326(구독 로그인), 이 컴퓨터 방식 세션 터미널(실험 스위치 끈 서버), 실측 전용 폴더와 3923번 포트. 고치기 전은 main a15d5fb(임시 worktree), 고친 뒤는 브랜치 `fix/terminal-stop-failure`(6d81367). 하네스 `measure-term.mjs api-error`(README.md 끝에 한 줄을 더하라는 요청, `MEASURE_MODEL`로 세션 모델 지정)
- **결과:** 고치기 전(a15d5fb)은 14.3초 실행 `5f520cdf` 열림, `run_finished`가 오지 않음(104.3초 하네스 시간 초과, 90초 기다림, 254.3초 정체 알림), 288.4초에도 `running` 참, 다음 요청이 새 실행이 아니라 열린 실행에 붙음
- **결과:** 고친 뒤(6d81367)는 14.7초 실행 `a599be2e` 열림, 17.6초 `failed` "API 오류(model_not_found)로 턴이 끝나 요청을 닫았습니다. 바뀐 파일은 없었습니다.", `running` 거짓, 다음 요청이 새 실행 `351876a9`로 열림. haiku 호출의 사용량(18.7초)이 닫힌 뒤 왔으나 끝 뒤 5초 창(ADR-213) 안이라 같은 실행에 붙음
- **결론:** 고치기 전 결함이 재현되고 고친 뒤에는 API 오류 턴이 그 자리에서 실패로 닫힘. 두 실측 모두 멈추기·지우기(200, 200)로 정리하고 studio를 껐으며 컨테이너·네트워크·볼륨·세션 폴더가 남지 않음을 확인함
- **한계:** 고치기 전과 고친 뒤를 한 번씩만 돌림. 이 방법은 첫 모델 호출에서 턴이 끝나 바뀐 파일이 없어 되돌리는 칸은 시험으로만 확인함(Edit 뒤 API 오류의 순간을 맞추려면 실제 사용 한도나 과부하가 필요)
- **한계:** 사용 한도(`rate_limit`)로 오는 훅의 모습은 보지 못하고 `model_not_found`로 같은 훅이 오는 것만 봄. desk 화면은 보지 않음

## 2026-12-18 진짜 claude QA: 시작 창 키·관문 토큰·자동 업데이트

- **목적:** 같은 날 병합한 변경이 실제 Claude Code 세션에서 어떻게 도는지 짧게 확인함.
  - 스크립트가 CLI 시작 창에 답하기(#1873, ADR-352)
  - 관문 훅 토큰을 에이전트가 보는 자리에서 뺀 것(#1887, ADR-357)
  - 사용량 소모 속도 예상(ADR-350)
- **방법:**
  - 환경: macOS arm64, 실제 Claude Code CLI 2.1.348(세션 도중 2.1.352로 자동 업데이트됨), 구독 로그인, 모델은 라우팅 규칙이 맞지 않아 기본 `claude-opus-5-5`. 이 컴퓨터 방식 세션 터미널, Node 엔진, 실험 스위치 없이 띄운 studio(3000번).
  - 코드: main 797891c3, 고친 뒤 af31fb17.
  - 프로젝트: 임시 폴더의 새 git 저장소(README.md·math.js)를 `registerFolder`로 등록함.
  - 조작: `jangseung new·read·keys·wait·status·send`로만 몲. desk 화면은 쓰지 않음.
- **결과(시작 창, ADR-352):**
  - `jangseung new`가 "10초 안에 실행이 시작되지 않았습니다 … 시작 창(폴더 신뢰 등)이 떠 있으면 답하세요" 경고를 냄.
  - 그 사이 `status`는 "입력 필요"였고, 확인 필요 항목은 "그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요"였음.
  - 이 CLI 판의 신뢰 창은 커서가 "No, exit"에 있어서 `keys Down Enter`로 답함(`startScreen: true`).
  - 세션마다 작업 폴더가 새로 생겨 두 세션 모두 신뢰 창이 떴음.
- **결과(첫 세션, 결함):** 신뢰 창에 답한 뒤 첫 요청이 게이트 실패로 닫힘. 사유는 "검증이 붙지 않은 CLI가 터미널에서 돌고 있습니다(pid 49491)"였고 화면에는 `✔ Update installed`가 떠 있었음. CLI 버전 폴더와 링크는 06:37:56에 바뀌었고, 걸린 pid는 세션 CLI 시작(06:37:22)과 다음 프로세스(06:38:13) 사이에 짧게 삶. 자동 업데이트가 띄운 자식 claude를 감시가 훅 없는 CLI로 본 것으로 판단함(#1898, 트러블슈팅 1120).
- **결과(같은 세션 다시 보냄):** `send`로 같은 요청을 다시 보내자 32초 만에 게이트 통과함. 체크포인트 1개가 남았고 math.js에 `mul`이 더해짐. 토큰은 출력 846→2048, $0.35→$0.47로 늘어 관측 전용 토큰으로 관측이 계속 들어옴.
- **결과(관문 토큰, ADR-357):** 값은 출력하지 않고 같은지만 견줌.
  - 관문 `settings.json`의 `env`에 훅 토큰이 없고 관측 머리글만 있음.
  - CLI 프로세스 환경(`ps eww`)에도 훅 토큰이 없음.
- **결과(고친 뒤, af31fb17):** 새 세션에서 CLI 프로세스 환경에 `DISABLE_AUTOUPDATER=1`이 있음. 신뢰 창을 키로 답한 뒤 38초 만에 게이트 통과함. 체크포인트 1개(README.md 한 줄).
- **결과(사용량 소모 속도):**
  - studio를 다시 띄운 직후에는 한도 값이 없음("잠시 뒤 다시 묻습니다", 예상은 "쓸 수 있는 한도 값이 없습니다").
  - 약 30분 뒤 5시간 14%·주간 89%가 들어옴. 예상은 "표본이 둘보다 적습니다"였음.
  - 같은 날 앞선 실행(03:14)에서는 `before_reset`(시간당 49.1%, 소진 예상 04:09, 초기화 04:20)으로 계산되는 것을 봄.
- **결론:** 스크립트만으로 새 폴더 → 시작 창 답 → 게이트 통과 → 체크포인트가 됨. 관문 토큰은 CLI 환경에 없음. 세션 도중 CLI 자동 업데이트와 감시가 부딪치는 결함을 찾아 고침.
- **정리:** QA 세션 셋(이번 둘과 전날 측정 세션)을 멈추고 지움. 등록한 프로젝트 둘(`qa-proj-1hhb3m`, `measure-proj-guwhro`)은 스크립트 제어에 지우기 명령이 없어 등록이 남음.
- **한계:**
  - 한 번씩 잰 값임.
  - 업데이트가 실제로 일어나는 상황에서 고침이 막는지는 재현하지 못함(이미 최신이었음). 업데이트를 끈 값이 CLI까지 가는 것만 봄.
  - 읽기 훅 지연, 세션 중 시크릿 가림, Rust 엔진(`--engine rust`), desk 화면은 이번에 돌리지 않음.


## 2026-12-19 시험용 Rust 엔진 진짜 claude 실측: 처음 띄우기·이어 붙이기·쓰다 만 글(#1806)
- **환경:**
  - macOS arm64, Claude Code v2.1.352(구독 로그인), 사용자 설정 `"tui": "fullscreen"`.
  - zsh + p10k 즉시 프롬프트, 이 컴퓨터 방식 터미널, `busybox:1.37` 서비스.
  - 서버: `jangseung-server --engine rust` 디버그 빌드. 처음에는 main bcdd1742에 #1956 첫 커밋을 얹은 빌드였고, 고친 뒤에는 59cf0a5d 빌드.
- **조작:**
  - `POST /api/sessions`로 새 세션을 만듦.
  - 터미널은 `POST /api/sessions/:id/terminal`로 열고 닫고 입력함. 화면은 SSE 스트림을 xterm으로 다시 그려 봄.
  - 서버는 PID로 끝내고 같은 환경으로 다시 띄움.
- **결과(처음 띄우기, #1951 고친 뒤):** 터미널을 열자 claude가 대화형으로 떴음. 고치기 전에는 같은 환경에서 `--print`로 빠져 바로 끝났음.
  - 원본 프로젝트 폴더를 claude에서 믿은 적이 없어 폴더 신뢰 창이 떴음(ADR-222대로 이어 적지 않음).
  - 신뢰 창의 커서는 "No, exit"에 있음. Enter만 보내면 claude가 끝나므로 `↓`·Enter로 답함.
- **결과(대화 기억, #1953 고친 뒤):**
  - 요청 하나("PINEAPPLE만 답하라")를 보낸 뒤 세션 파일에 그 대화 id가 남음.
  - claude를 나갔다가 다시 띄우고 요청 없이 나가도 id가 그대로였음. 새 실행의 훅은 돌았음(`cli alive` true→false).
- **결과(이어 붙이기, ADR-185):**
  - 같은 서버에서 닫았다 열면 새 대화로 뜸. ADR-185 결정 3대로이며 결함이 아님.
  - 서버를 다시 띄우고 세션을 이어서 작업한 뒤 처음 연 터미널은 그 대화를 이어 붙였음(`SessionStart:resume`, 앞의 요청과 답이 화면에 있음).
- **결과(쓰다 만 글, #1955):**
  - 첫 커밋(전체 화면 조건)만 얹은 빌드에서는 저장 파일이 생기지 않았음.
  - 진짜 화면을 읽기 함수에 넣어 원인을 찾음: 이 판의 claude는 입력창 첫 줄을 `❯`+U+00A0으로 그림(트러블슈팅 1236).
  - 고친 빌드에서 전체 화면 입력창의 글이 저장됨.
  - 서버를 다시 띄워 이어 붙인 claude의 빈 입력창에 그 글이 돌아왔고, Enter는 보내지 않음(대화 파일에 그 글이 없음).
  - claude가 스스로 되살린 것이 아님: 그 앞의 이어 붙이기에서는 이전 프로세스의 입력창에 남긴 글(저장되지 않은 빌드에서 쓴 글)이 돌아오지 않았음.
- **결과(화면 꼬리):**
  - 같은 서버에서 닫았다 열 때와 서버를 다시 띄운 뒤 열 때 모두, 스트림 앞에 저장된 화면과 구분 줄이 붙음.
  - 다시 열 때마다 구분 줄이 하나씩 늘어남(저장된 꼬리가 앞의 구분 줄을 품음). 꼬리 크기 상한이 있어 계속 늘지는 않음.
- **결과(지우기, #1936):**
  - 두 세션을 `POST /api/sessions/:id/delete`로 지움. 둘 다 200이고 세션 폴더가 지워짐.
  - `~/.claude.json`에서 두 폴더의 신뢰 키가 빠짐. 그중 하나는 claude가 신뢰 창에서 직접 적은 키였음.
- **결론:** 처음 띄우기·대화 기억·이어 붙이기·쓰다 만 글 저장과 되살리기·화면 꼬리·지우기가 진짜 claude에서 이어서 됨. 실측에서 결함 셋(#1951·#1953·#1955)을 찾아 고침.
- **한계:**
  - 한 번씩 잰 값임. 진짜 모델 호출은 요청 하나(주간 한도 약 89% 사용 상태).
  - Node 기본 엔진과 desk 화면으로는 이번에 돌리지 않음. 그래서 `docs/status.md`의 날짜는 고치지 않음(#1806 결정 5).
  - 인라인 그리기(전체 화면 모드가 아닌 claude)의 입력창은 진짜 화면으로 재지 않음. U+00A0 규칙은 두 모드에 함께 적용되지만, 인라인 모드의 실제 모양은 확인하지 않았음.

## 2026-12-19 지원 경로 세션 터미널 실측: 처음 띄우기·이어 붙이기·쓰다 만 글(#1960)
- **환경:**
  - macOS arm64, Claude Code v2.1.352(구독 로그인), 사용자 설정 `"tui": "fullscreen"`, zsh + p10k 즉시 프롬프트.
  - studio는 main 57469777(#1952·#1954·#1956 머지 뒤), Node 기본 엔진, 이 컴퓨터 방식 터미널, `jangseung launch`(포트 3000).
  - 프로젝트는 2026-12-18 QA 때 등록한 임시 폴더의 git 저장소 하나.
- **조작:**
  - `jangseung new <프로젝트> "<요청>" --backend claude-code`로 세션을 만들고 첫 요청을 보냄.
  - 신뢰 창은 `jangseung keys Down Enter`로 답함.
  - 입력창에 넣는 글은 `POST /api/sessions/:id/terminal`의 `input`(Enter 없음)으로 보냄.
  - studio는 `jangseung stop`·`launch`로 다시 띄우고, 세션은 `POST /api/sessions/:id/resume`으로 이어서 작업하게 함.
- **결과:**
  - 처음 띄우기: 터미널을 열자 claude가 대화형으로 떠서 폴더 신뢰 창을 띄움(#1951 전에는 `--print`로 빠져 끝났음).
  - 대화 기억: 요청("KIWI만 답하라")에 답한 뒤 세션 파일에 그 대화 id가 남음.
  - 쓰다 만 글 저장: 전체 화면 입력창에 넣은 글이 약 12초 안에 `.git/b-studio/terminal-draft.json`에 저장됨(#1956 전에는 저장되지 않았음).
  - 이어 붙이기와 되살리기: studio를 다시 띄우고 이어서 작업한 뒤 처음 연 터미널이 그 대화를 이어 붙였음(`SessionStart:resume`, 앞 요청과 답이 화면에 있음). 빈 입력창에는 쓰다 만 글이 돌아왔고 Enter는 보내지 않음(대화 파일에 그 글이 없음).
  - 지우기: 세션을 멈추고 지우자 세션 폴더와 `~/.claude.json`의 그 폴더 키(신뢰 창에서 claude가 적은 키)가 빠짐.
- **관측:**
  - 2026-12-18 QA 세션 둘의 신뢰 키가 폴더 없이 남아 있었음.
  - Node 지우기는 신뢰 키 거두기를 최선 노력으로 하고 실패하면 로그만 남김. 당시 #1946(설정 파일의 이스케이프 섞임으로 거두기 거절) 전이라 그 거두기가 실패한 것으로 봄(그날 로그는 남아 있지 않아 확인하지 못함).
  - 오늘 고친 뒤의 지우기는 키를 거둠. 남은 두 키는 없는 폴더를 가리키며, 돌고 있는 claude들이 다시 쓰는 파일이라 손으로 고치지 않음.
- **결론:** 지원 경로에서 처음 띄우기·대화 기억·이어 붙이기·쓰다 만 글 저장과 되살리기·지우기가 진짜 claude로 이어서 됨.
- **한계:**
  - 한 번씩 잰 값임. 진짜 모델 호출은 요청 하나.
  - desk 화면으로는 돌리지 않음(스크립트 제어와 API만).
  - 인라인 그리기(전체 화면 모드가 아닌 claude)의 입력창은 진짜 화면으로 재지 않음.
