import { mkdir, mkdtemp, open, readdir, readFile, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { loadProject, parseSpec, SpecError } from './load';

const ORDERS_SPEC = `
version: 1
name: orders
services:
  web:
    source: managed
    template: nextjs
    path: web
    port: 3000
    preview: browser
    ready: { path: / }
  api:
    source: managed
    template: spring-boot
    path: api
    port: 8080
    preview: openapi
    ready: { path: /actuator/health, timeoutSeconds: 600 }
    contract: { extract: /v3/api-docs }
  legacy-users:
    source: external
    baseUrl: https://users.internal.example.com
`;

describe('parseSpec', () => {
  it('managed와 external 서비스를 함께 읽고 기본값을 채운다', () => {
    const spec = parseSpec(ORDERS_SPEC);

    expect(spec.compose).toBe('compose.yaml');
    expect(spec.services.web).toMatchObject({ source: 'managed', port: 3000 });
    expect(spec.services.api).toMatchObject({ ready: { expectStatus: 200, timeoutSeconds: 600 } });
    expect(spec.services['legacy-users']).toMatchObject({ source: 'external', preview: 'openapi' });
    expect(spec.repository).toBeUndefined();
  });

  it('배포 설정은 더는 받지 않고 지우라고 알린다', () => {
    expect(() => parseSpec(`${ORDERS_SPEC}deploy:\n  services:\n    web: { port: 8300 }\n`)).toThrow('`deploy`는 더는 지원하지 않습니다. 이 항목을 지우세요');
  });

  it('모노레포 하위 폴더 연동은 명시해야 켜지고, main 따라잡기(autoCatchUp)는 기본으로 켜진다', () => {
    expect(parseSpec(`${ORDERS_SPEC}repository: {}\n`).repository).toEqual({ monorepo: false, autoCatchUp: true });
    expect(parseSpec(`${ORDERS_SPEC}repository:\n  monorepo: true\n`).repository).toEqual({ monorepo: true, autoCatchUp: true });
    expect(parseSpec(`${ORDERS_SPEC}repository:\n  autoCatchUp: false\n`).repository).toEqual({ monorepo: false, autoCatchUp: false });
    expect(() => parseSpec(`${ORDERS_SPEC}repository:\n  monorepo: "yes"\n`)).toThrow(SpecError);
  });

  it('PR 자동 리뷰 설정은 절이 없어도 기본값(켬·2라운드)이 채워지고, 범위를 벗어나면 거부한다', () => {
    expect(parseSpec(ORDERS_SPEC).review).toEqual({ auto: true, maxRounds: 2 });
    expect(parseSpec(`${ORDERS_SPEC}review: {}\n`).review).toEqual({ auto: true, maxRounds: 2 });
    expect(parseSpec(`${ORDERS_SPEC}review:\n  auto: false\n  maxRounds: 1\n`).review).toEqual({ auto: false, maxRounds: 1 });
    expect(parseSpec(`${ORDERS_SPEC}review:\n  maxRounds: 3\n`).review).toEqual({ auto: true, maxRounds: 3 });
    expect(() => parseSpec(`${ORDERS_SPEC}review:\n  maxRounds: 0\n`)).toThrow(SpecError);
    expect(() => parseSpec(`${ORDERS_SPEC}review:\n  maxRounds: 4\n`)).toThrow(SpecError);
  });

  it('프로젝트 지침 설정은 절이 없어도 기본값(켬·AGENTS.md·8,000자)이 채워지고, 값을 바꿀 수 있다', () => {
    expect(parseSpec(ORDERS_SPEC).guide).toEqual({ file: 'AGENTS.md', maxChars: 8_000, enabled: true });
    expect(parseSpec(`${ORDERS_SPEC}guide: {}\n`).guide).toEqual({ file: 'AGENTS.md', maxChars: 8_000, enabled: true });
    expect(parseSpec(`${ORDERS_SPEC}guide:\n  file: CLAUDE.md\n  maxChars: 2000\n`).guide).toEqual({ file: 'CLAUDE.md', maxChars: 2_000, enabled: true });
    expect(parseSpec(`${ORDERS_SPEC}guide:\n  enabled: false\n`).guide).toEqual({ file: 'AGENTS.md', maxChars: 8_000, enabled: false });
    expect(() => parseSpec(`${ORDERS_SPEC}guide:\n  maxChars: 0\n`)).toThrow(SpecError);
    expect(() => parseSpec(`${ORDERS_SPEC}guide:\n  maxChars: -1\n`)).toThrow(SpecError);
  });

  it('계획-실행 분리 모델 설정은 절이 없으면 undefined이고, 있으면 plan·execute를 그대로 읽는다', () => {
    expect(parseSpec(ORDERS_SPEC).models).toBeUndefined();
    expect(parseSpec(`${ORDERS_SPEC}models:\n  plan: opus\n  execute: sonnet\n`).models).toEqual({ plan: 'opus', execute: 'sonnet' });
    expect(parseSpec(`${ORDERS_SPEC}models:\n  plan: opus\n`).models).toEqual({ plan: 'opus' });
    // 역할별 리뷰 모델(#1452)
    expect(parseSpec(`${ORDERS_SPEC}models:\n  review: opus\n`).models).toEqual({ review: 'opus' });
    expect(() => parseSpec(`${ORDERS_SPEC}models:\n  review: ""\n`)).toThrow(SpecError);
    expect(() => parseSpec(`${ORDERS_SPEC}models:\n  plan: ""\n`)).toThrow(SpecError);
  });

  it('체크포인트 커밋 제목 설정(ADR-080)은 절이 없어도 기본값(conventional commits 켬)이 채워지고, 끌 수 있다', () => {
    expect(parseSpec(ORDERS_SPEC).checkpoints).toEqual({ conventionalCommits: true });
    expect(parseSpec(`${ORDERS_SPEC}checkpoints: {}\n`).checkpoints).toEqual({ conventionalCommits: true });
    expect(parseSpec(`${ORDERS_SPEC}checkpoints:\n  conventionalCommits: false\n`).checkpoints).toEqual({ conventionalCommits: false });
  });

  it('지운 디자인 항목(design·pageChecks[].compare)은 까닭과 함께 거절한다', () => {
    const design = captureError(() => parseSpec(`${ORDERS_SPEC}design:\n  figma:\n    fileUrl: "https://www.figma.com/design/abc/x"\n`));
    expect(design.issues).toContain('design: `design`은 더는 지원하지 않습니다. 이 항목을 지우세요');

    const compare = captureError(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, compare: { reference: design/home.png, maxDiffRatio: 0.1 } }\n`),
    );
    expect(compare.issues).toContain('workflow.pageChecks.0.compare: `pageChecks[].compare`는 더는 지원하지 않습니다. 이 항목을 지우세요');
  });

  it('워크플로 정책의 단계와 보호 경로를 읽고 잘못된 단계를 거부한다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  required: [plan, implement, run, test, checkpoint]
  tests:
    - { name: unit, service: api, command: [./gradlew, test] }
  allowedTools: [read_file, edit_file]
  protectedPaths: [.env, infra]
`);
    expect(spec.workflow).toMatchObject({
      required: ['plan', 'implement', 'run', 'test', 'checkpoint'],
      tests: [{ name: 'unit', service: 'api', command: ['./gradlew', 'test'], maxAttempts: 1 }],
      allowedTools: ['read_file', 'edit_file'],
      protectedPaths: ['.env', 'infra'],
    });
    expect(() => parseSpec(`${ORDERS_SPEC}workflow:
  required: [plan, deploy]
`)).toThrow(SpecError);
  });

  it('평가 자산은 프로젝트 상대 경로만 받고, test를 필수로 둘 때 tests를 대신하지 못한다(ADR-175)', () => {
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  evaluationAssets: [tests/acceptance, scripts/grade.py]\n`).workflow?.evaluationAssets).toEqual([
      'tests/acceptance',
      'scripts/grade.py',
    ]);
    // 프로젝트 밖 경로(절대·상위)는 거부한다
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  evaluationAssets: [/etc/passwd]\n`)).issues.some((issue) => issue.startsWith('workflow.evaluationAssets'))).toBe(true);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  evaluationAssets: [../secret]\n`)).issues.some((issue) => issue.startsWith('workflow.evaluationAssets'))).toBe(true);
    // 평가 자산은 테스트를 돌리는 수단이 아니다: required에 test가 있으면 tests가 최소 하나 필요하다
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  required: [plan, test, checkpoint]\n  evaluationAssets: [tests/acceptance]\n`)).issues).toEqual([
      'workflow.tests: required에 test가 있으면 실행할 tests가 최소 1개 필요합니다',
    ]);
  });

  it('턴 상한(workflow.maxTurns)을 읽고, 생략하면 undefined이며, 범위 밖 값은 거부한다(ADR-131)', () => {
    expect(parseSpec(`${ORDERS_SPEC}`).workflow?.maxTurns).toBeUndefined();
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  maxTurns: 30\n`).workflow?.maxTurns).toBe(30);
    expect(() => parseSpec(`${ORDERS_SPEC}workflow:\n  maxTurns: 0\n`)).toThrow(SpecError);
    expect(() => parseSpec(`${ORDERS_SPEC}workflow:\n  maxTurns: 301\n`)).toThrow(SpecError);
  });

  it('실행할 수단이 없는 test·browser_check를 필수 단계로 두면 거부한다', () => {
    const noTests = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  required: [plan, test, checkpoint]\n`));
    expect(noTests.issues).toEqual(['workflow.tests: required에 test가 있으면 실행할 tests가 최소 1개 필요합니다']);
    const noPages = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  required: [browser_check]\n`));
    expect(noPages.issues).toEqual(['workflow.pageChecks: required에 browser_check가 있으면 확인할 pageChecks가 최소 1개 필요합니다']);
    const duplicate = captureError(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  tests:\n    - { name: unit, service: api, command: [a] }\n    - { name: unit, service: web, command: [b] }\n`),
    );
    expect(duplicate.issues).toEqual(["workflow.tests.1.name: 테스트 이름 'unit'이 중복됩니다"]);
    const httpOnly = captureError(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, viewport: { width: 390, height: 844 }, noHorizontalScroll: true }\n`),
    );
    expect(httpOnly.issues).toEqual([
      'workflow.pageChecks.0.viewport: viewport는 mode: browser에서만 쓸 수 있습니다',
      'workflow.pageChecks.0.noHorizontalScroll: noHorizontalScroll은 mode: browser에서만 쓸 수 있습니다',
    ]);
    expect(
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, viewport: { width: 390, height: 844 }, noHorizontalScroll: true }\n`).workflow
        ?.pageChecks?.[0],
    ).toMatchObject({ mode: 'browser', viewport: { width: 390, height: 844 }, noHorizontalScroll: true, allowConsoleErrors: false });
    // //host 경로는 URL 해석에서 다른 호스트를 가리키므로 ready.path와 같은 규칙으로 막는다
    expect(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: //evil.example.com }\n`)).toThrow(SpecError);
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /orders }\n`).workflow?.pageChecks).toEqual([
      { service: 'web', path: '/orders', mode: 'http', expectStatus: 200, allowConsoleErrors: false, noHorizontalScroll: false },
    ]);
  });

  it('ready.path는 URL 해석이 다르게 읽는 글자(역슬래시·제어 문자)를 거부한다(트러블슈팅 192)', () => {
    const withReady = (yamlPath: string) => ORDERS_SPEC.replace('ready: { path: / }', `ready: { path: ${yamlPath} }`);
    // `new URL('/\\example.com/', base)`는 example.com이 된다. YAML 큰따옴표 안의 이스케이프로 실제 글자를 만든다
    for (const rejected of ['"/\\\\example.com/"', '"/\\t/example.com/"', '"/\\n/example.com/"', '"/\\r/example.com/"', '"/a\\u0000b"', '"/a\\u007fb"', '"/a\\\\b"']) {
      expect(() => parseSpec(withReady(rejected)), rejected).toThrow(SpecError);
    }
    // 이미 거부하던 것과 정상 경로는 그대로다
    expect(() => parseSpec(withReady('//evil.example.com'))).toThrow(SpecError);
    for (const accepted of ['/', '/actuator/health/readiness', '"/검색"', '"/a b"', '/a%5Cb', '"/a?x=1#y"']) {
      expect(parseSpec(withReady(accepted)).services.web, accepted).toMatchObject({ ready: { expectStatus: 200 } });
    }
    // 다른 SERVICE_PATH 자리는 이 규칙을 받지 않는다(contracts 경로는 확인에 쓰지 않는다)
    expect(parseSpec(ORDERS_SPEC.replace('extract: /v3/api-docs', 'extract: "/a\\\\b"')).services.api).toMatchObject({ contract: { extract: '/a\\b' } });
  });

  it('autoPageChecks는 서비스·모드·상한·동적 값 규칙을 검사하고 기본값을 채운다', () => {
    // 기본값: http, 200, 5개
    const parsed = parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web }\n`).workflow?.autoPageChecks;
    expect(parsed).toEqual({ service: 'web', mode: 'http', expectStatus: 200, maxPages: 5 });

    const full = parseSpec(
      `${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, mode: browser, expectStatus: 201, maxPages: 10, sampleParams: { id: "1", slug: "a-b_c" }, viewport: { width: 390, height: 844 } }\n`,
    ).workflow?.autoPageChecks;
    expect(full).toMatchObject({ mode: 'browser', expectStatus: 201, maxPages: 10, sampleParams: { id: '1', slug: 'a-b_c' }, viewport: { width: 390, height: 844 } });

    // 상한 범위(1~10)를 벗어나면 거부한다
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, maxPages: 0 }\n`)).issues).toEqual([
      'workflow.autoPageChecks.maxPages: Too small: expected number to be >=1',
    ]);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, maxPages: 11 }\n`)).issues).toEqual([
      'workflow.autoPageChecks.maxPages: maxPages는 최대 10개까지 쓸 수 있습니다',
    ]);
    // 값은 경로 조각으로 안전한 문자만 받는다(여기에 이상한 값이 들어가면 URL이 깨진다)
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, sampleParams: { id: "../etc/passwd" } }\n`)).issues).toEqual([
      'workflow.autoPageChecks.sampleParams.id: 경로 조각으로 안전한 문자(영문·숫자·_·-)만 쓸 수 있습니다',
    ]);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, sampleParams: { "a/b": "1" } }\n`)).issues).toEqual([
      'workflow.autoPageChecks.sampleParams.a/b: 세그먼트 이름은 영문·숫자·_·-만 쓸 수 있습니다',
    ]);
    // http 모드에서 viewport를 받으면 검사한 것처럼 보이기만 한다
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, viewport: { width: 390, height: 844 } }\n`)).issues).toEqual([
      'workflow.autoPageChecks.viewport: viewport는 mode: browser에서만 쓸 수 있습니다',
    ]);
  });

  it('autoPageChecks.dynamicRouteProbe·sampleIdFrom을 읽고, 함께 끄면 거부한다(ADR-078)', () => {
    // 생략하면 undefined(켠 것과 같다). 굳이 기본값을 채우지 않아 이전 설정과 그대로 호환된다
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web }\n`).workflow?.autoPageChecks?.dynamicRouteProbe).toBeUndefined();

    const off = parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, dynamicRouteProbe: false }\n`).workflow?.autoPageChecks;
    expect(off?.dynamicRouteProbe).toBe(false);

    const from = parseSpec(
      `${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, sampleIdFrom: { service: api, path: /api/orders, jsonPath: "$[0].id" } }\n`,
    ).workflow?.autoPageChecks;
    expect(from?.sampleIdFrom).toEqual({ service: 'api', path: '/api/orders', jsonPath: '$[0].id' });

    // dynamicRouteProbe를 끄면 sampleIdFrom은 쓰이지 않으므로, 함께 적으면 설정 오류로 거부한다
    expect(
      captureError(() =>
        parseSpec(
          `${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, dynamicRouteProbe: false, sampleIdFrom: { service: api, path: /api/orders, jsonPath: "$[0].id" } }\n`,
        ),
      ).issues,
    ).toEqual(['workflow.autoPageChecks.sampleIdFrom: sampleIdFrom은 dynamicRouteProbe를 끄면 쓰이지 않습니다']);
  });

  it('autoPageChecks.followImports는 생략하면 켠 것과 같고 false로 끌 수 있다(ADR-154)', () => {
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web }\n`).workflow?.autoPageChecks?.followImports).toBeUndefined();
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, followImports: false }\n`).workflow?.autoPageChecks?.followImports).toBe(false);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  autoPageChecks: { service: web, followImports: "no" }\n`)).issues).toHaveLength(1);
  });

  it('pageChecks.allowLoadingPlaceholder는 browser 전용이다(ADR-078)', () => {
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, allowLoadingPlaceholder: true }\n`)).issues).toEqual([
      'workflow.pageChecks.0.allowLoadingPlaceholder: allowLoadingPlaceholder는 mode: browser에서만 쓸 수 있습니다',
    ]);
    expect(
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, allowLoadingPlaceholder: true }\n`).workflow?.pageChecks?.[0]
        ?.allowLoadingPlaceholder,
    ).toBe(true);
  });

  it('pageChecks.expectInViewport는 browser 전용이고 1~5개의 비어 있지 않은 글자만 받는다(ADR-161)', () => {
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectInViewport: ["바로 주문"] }\n`)).issues).toEqual([
      'workflow.pageChecks.0.expectInViewport: expectInViewport는 mode: browser에서만 쓸 수 있습니다',
    ]);
    expect(
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, expectInViewport: ["바로 주문", "로그인"] }\n`).workflow?.pageChecks?.[0]
        ?.expectInViewport,
    ).toEqual(['바로 주문', '로그인']);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, expectInViewport: [] }\n`)).issues).toHaveLength(1);
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, expectInViewport: [""] }\n`)).issues).toHaveLength(1);
    expect(
      captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, expectInViewport: [a, b, c, d, e, f] }\n`)).issues,
    ).toHaveLength(1);
  });

  it('pageChecks.fallbackProbe는 browser 전용이고, 그 자리를 가리키는 서비스는 managed여야 한다(fix/frontend-backend-url)', () => {
    expect(
      captureError(() =>
        parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, fallbackProbe: { service: api, path: /actuator/health } }\n`),
      ).issues,
    ).toEqual(['workflow.pageChecks.0.fallbackProbe: fallbackProbe는 mode: browser에서만 쓸 수 있습니다']);
    expect(
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, fallbackProbe: { service: api, path: /actuator/health } }\n`).workflow
        ?.pageChecks?.[0]?.fallbackProbe,
    ).toEqual({ service: 'api', path: '/actuator/health' });
  });

  it('browser 모드의 상호작용 단계를 읽고, http 모드나 잘못된 단계를 거부한다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  pageChecks:
    - service: web
      path: /orders
      mode: browser
      steps:
        - { click: "[data-testid=refresh]" }
        - { fill: { selector: "#q", text: "김토스" } }
        - { press: Enter }
        - { waitFor: "text=김토스" }
      expectText: 김토스
`);
    const page = spec.workflow?.pageChecks?.[0];
    expect(page).toMatchObject({ mode: 'browser', expectText: '김토스' });
    expect(page?.steps).toEqual([
      { click: '[data-testid=refresh]' },
      { fill: { selector: '#q', text: '김토스' } },
      { press: 'Enter' },
      { waitFor: 'text=김토스' },
    ]);

    const httpSteps = captureError(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, steps: [{ click: "#a" }] }\n`),
    );
    expect(httpSteps.issues).toEqual(['workflow.pageChecks.0.steps: steps는 mode: browser에서만 쓸 수 있습니다']);

    const both = captureError(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, steps: [{ click: "#a", fill: { selector: "#q", text: x } }] }\n`),
    );
    expect(both.issues).toEqual(['workflow.pageChecks.0.steps.0: 단계에는 click, fill, press, waitFor 중 정확히 하나를 적어야 합니다']);

    const empty = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, steps: [{}] }\n`));
    expect(empty.issues).toEqual(['workflow.pageChecks.0.steps.0: 단계에는 click, fill, press, waitFor 중 정확히 하나를 적어야 합니다']);
  });

  it('동시 요청 확인은 범위·경로·헤더 비밀 금지를 검사하고, expect에 조건이 필요하다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  concurrencyChecks:
    - name: stock
      service: api
      method: POST
      path: /api/products/1/orders
      body: '{"qty":1}'
      headers: { content-type: application/json }
      concurrent: 10
      expect:
        successCount: { exactly: 1 }
        then: { method: GET, path: /api/products/1, jsonPath: "$.stock", equals: 0 }
`);
    expect(spec.workflow?.concurrencyChecks?.[0]).toMatchObject({
      name: 'stock',
      service: 'api',
      method: 'POST',
      path: '/api/products/1/orders',
      body: '{"qty":1}',
      headers: { 'content-type': 'application/json' },
      concurrent: 10,
      expect: { successCount: { exactly: 1 }, then: { method: 'GET', path: '/api/products/1', jsonPath: '$.stock', equals: 0 } },
    });

    const oneLiner = (line: string) => captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  concurrencyChecks:\n    - ${line}\n`));
    // concurrent는 2~20만 받는다
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, concurrent: 1, expect: { allStatusIn: [200] } }').issues).toEqual(expect.arrayContaining([expect.stringContaining('concurrent')]));
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, concurrent: 21, expect: { allStatusIn: [200] } }').issues).toEqual(expect.arrayContaining([expect.stringContaining('concurrent')]));
    // //host 경로는 다른 호스트를 가리키므로 거부
    expect(oneLiner('{ name: a, service: api, method: GET, path: //evil.example.com, concurrent: 2, expect: { allStatusIn: [200] } }').issues.some((issue) => issue.startsWith('workflow.concurrencyChecks.0.path'))).toBe(true);
    // 비밀 값을 담는 인증 헤더는 거부
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, headers: { Authorization: "Bearer x" }, concurrent: 2, expect: { allStatusIn: [200] } }').issues).toEqual([
      'workflow.concurrencyChecks.0.headers: 비밀 값을 담는 인증 헤더는 쓸 수 없습니다. 인증이 필요하면 서비스가 secrets의 환경 변수를 읽게 하세요',
    ]);
    // 헤더는 5개까지
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, headers: { a: "1", b: "2", c: "3", d: "4", e: "5", f: "6" }, concurrent: 2, expect: { allStatusIn: [200] } }').issues.some((issue) => issue.startsWith('workflow.concurrencyChecks.0.headers'))).toBe(true);
    // expect에는 조건이 최소 하나 필요하다
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, concurrent: 2, expect: {} }').issues).toEqual(expect.arrayContaining([expect.stringContaining('expect에는')]));
    // successCount에는 exactly나 atMost가 필요하다
    expect(oneLiner('{ name: a, service: api, method: GET, path: /, concurrent: 2, expect: { successCount: {} } }').issues).toEqual(expect.arrayContaining([expect.stringContaining('successCount에는')]));

    // required에 concurrency_check가 있으면 최소 하나 필요
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  required: [concurrency_check]\n`)).issues).toEqual([
      'workflow.concurrencyChecks: required에 concurrency_check가 있으면 실행할 concurrencyChecks가 최소 1개 필요합니다',
    ]);
    // 이름 중복
    const duplicate = captureError(() =>
      parseSpec(
        `${ORDERS_SPEC}workflow:\n  concurrencyChecks:\n    - { name: same, service: api, method: GET, path: /, concurrent: 2, expect: { allStatusIn: [200] } }\n    - { name: same, service: web, method: GET, path: /, concurrent: 2, expect: { allStatusIn: [200] } }\n`,
      ),
    );
    expect(duplicate.issues).toEqual(["workflow.concurrencyChecks.1.name: 동시 요청 확인 이름 'same'이 중복됩니다"]);
  });

  it('부하 확인은 응답 시간 기준이 필요하고, 범위·경로·헤더를 검사한다 (ADR-163)', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  loadChecks:
    - name: orders-p95
      service: api
      method: POST
      path: "/api/orders?key={{uuid}}"
      body: '{"qty":1,"n":{{seq}}}'
      headers: { Idempotency-Key: "k-{{uuid}}" }
      concurrent: 1000
      requests: 5000
      warmup: 50
      expect: { p95Ms: 200, latencyOf: [409], successCount: { exactly: 50 }, allStatusIn: [201, 409] }
`);
    expect(spec.workflow?.loadChecks?.[0]).toEqual({
      name: 'orders-p95',
      service: 'api',
      method: 'POST',
      path: '/api/orders?key={{uuid}}',
      body: '{"qty":1,"n":{{seq}}}',
      headers: { 'Idempotency-Key': 'k-{{uuid}}' },
      concurrent: 1000,
      requests: 5000,
      warmup: 50,
      expect: { p95Ms: 200, latencyOf: [409], successCount: { exactly: 50 }, allStatusIn: [201, 409] },
    });
    // requests와 warmup은 생략할 수 있다
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  loadChecks:\n    - { name: a, service: api, method: GET, path: /, concurrent: 1, expect: { maxMs: 50 } }\n`).workflow?.loadChecks?.[0]).toMatchObject({ concurrent: 1, warmup: 0 });

    const oneLiner = (line: string) => captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  loadChecks:\n    - ${line}\n`)).issues;
    const base = 'name: a, service: api, method: GET';
    // 응답 시간 기준이 없으면 부하 확인이 아니다
    expect(oneLiner(`{ ${base}, path: /, concurrent: 10, expect: { allStatusIn: [200] } }`)).toEqual([
      'workflow.loadChecks.0.expect: expect에는 응답 시간 기준(p50Ms·p95Ms·p99Ms·maxMs) 중 하나가 필요합니다. 건수만 볼 것이면 concurrencyChecks를 쓰세요',
    ]);
    expect(oneLiner(`{ ${base}, path: /, concurrent: 10, expect: { p95Ms: 0 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.expect.p95Ms'))).toBe(true);
    // 동시 1~1000, 전체 10000까지, 준비 1000까지
    expect(oneLiner(`{ ${base}, path: /, concurrent: 0, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.concurrent'))).toBe(true);
    expect(oneLiner(`{ ${base}, path: /, concurrent: 1001, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.concurrent'))).toBe(true);
    expect(oneLiner(`{ ${base}, path: /, concurrent: 10, requests: 10001, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.requests'))).toBe(true);
    expect(oneLiner(`{ ${base}, path: /, concurrent: 10, warmup: 1001, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.warmup'))).toBe(true);
    // 전체 건수가 연결 수보다 적을 수 없다
    expect(oneLiner(`{ ${base}, path: /, concurrent: 10, requests: 9, expect: { p95Ms: 200 } }`)).toEqual(['workflow.loadChecks.0.requests: requests는 concurrent 이상이어야 합니다']);
    // //host 경로, 공백·줄바꿈·비ASCII 문자가 든 경로는 거부
    expect(oneLiner(`{ ${base}, path: //evil.example.com, concurrent: 2, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.path'))).toBe(true);
    expect(oneLiner(`{ ${base}, path: "/a b", concurrent: 2, expect: { p95Ms: 200 } }`)).toEqual(['workflow.loadChecks.0.path: path에는 공백·줄바꿈·비ASCII 문자를 쓸 수 없습니다(퍼센트 인코딩해서 적으세요)']);
    expect(oneLiner(`{ ${base}, path: "/a\\r\\nHost: evil", concurrent: 2, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.path'))).toBe(true);
    expect(oneLiner(`{ ${base}, path: "/검색", concurrent: 2, expect: { p95Ms: 200 } }`).some((issue) => issue.startsWith('workflow.loadChecks.0.path'))).toBe(true);
    // 비밀 값을 담는 인증 헤더, 줄바꿈이 든 헤더 값은 거부
    expect(oneLiner(`{ ${base}, path: /, headers: { Authorization: "Bearer x" }, concurrent: 2, expect: { p95Ms: 200 } }`)).toEqual([
      'workflow.loadChecks.0.headers: 비밀 값을 담는 인증 헤더는 쓸 수 없습니다. 인증이 필요하면 서비스가 secrets의 환경 변수를 읽게 하세요',
    ]);
    expect(oneLiner(`{ ${base}, path: /, headers: { X-A: "1\\r\\nX-B: 2" }, concurrent: 2, expect: { p95Ms: 200 } }`)).toEqual(['workflow.loadChecks.0.headers: headers 값에는 줄바꿈·제어 문자·비ASCII 문자를 쓸 수 없습니다']);

    // required에 load_check가 있으면 최소 하나 필요
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  required: [load_check]\n`)).issues).toEqual(['workflow.loadChecks: required에 load_check가 있으면 실행할 loadChecks가 최소 1개 필요합니다']);
    // 이름은 테스트·동시 요청 확인과도 겹칠 수 없다
    const duplicate = captureError(() =>
      parseSpec(
        `${ORDERS_SPEC}workflow:\n  tests:\n    - { name: same, service: api, command: [echo, ok] }\n  loadChecks:\n    - { name: same, service: api, method: GET, path: /, concurrent: 2, expect: { p95Ms: 200 } }\n`,
      ),
    );
    expect(duplicate.issues).toEqual(["workflow.loadChecks.0.name: 부하 확인 이름 'same'이 중복됩니다"]);
    // 최대 5개
    const six = Array.from({ length: 6 }, (_, index) => `    - { name: l${index}, service: api, method: GET, path: /, concurrent: 2, expect: { p95Ms: 200 } }`).join('\n');
    expect(captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  loadChecks:\n${six}\n`)).issues).toEqual(['workflow.loadChecks: loadChecks는 최대 5개까지 쓸 수 있습니다']);
  });

  it('maxLoadMs는 browser 모드에서만 받는다', () => {
    expect(parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, maxLoadMs: 2000 }\n`).workflow?.pageChecks?.[0]).toMatchObject({
      maxLoadMs: 2000,
    });
    const http = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, maxLoadMs: 2000 }\n`));
    expect(http.issues).toEqual(['workflow.pageChecks.0.maxLoadMs: maxLoadMs는 mode: browser에서만 쓸 수 있습니다']);
  });

  it('expectFromApi는 api 서비스·경로·jsonPath를 받고, 경로와 jsonPath를 좁게 검사한다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  pageChecks:
    - service: web
      path: /orders
      expectText: 주문 목록
      expectFromApi: { service: api, path: /api/orders, jsonPath: "$[0].customerName" }
`);
    expect(spec.workflow?.pageChecks?.[0]).toMatchObject({
      service: 'web',
      path: '/orders',
      mode: 'http',
      expectStatus: 200,
      expectText: '주문 목록',
      expectFromApi: { service: 'api', path: '/api/orders', jsonPath: '$[0].customerName' },
    });

    // api 경로도 페이지 경로와 같은 규칙으로 //host를 거부한다
    expect(() =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectFromApi: { service: api, path: //evil.example/x, jsonPath: "$.a" } }\n`),
    ).toThrow(SpecError);
    // jsonPath는 비어 있을 수 없다
    const empty = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectFromApi: { service: api, path: /api, jsonPath: "" } }\n`));
    expect(empty.issues.some((issue) => issue.startsWith('workflow.pageChecks.0.expectFromApi.jsonPath'))).toBe(true);
  });

  it('expectAnyText는 1~5개의 문구를 받고, expectText와 함께 쓸 수 있다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:
  pageChecks:
    - { service: web, path: /dashboard, expectStatus: 200, expectText: 주문, expectAnyText: ["45000", "45,000"] }
`);
    expect(spec.workflow?.pageChecks?.[0]).toMatchObject({
      service: 'web',
      path: '/dashboard',
      mode: 'http',
      expectStatus: 200,
      expectText: '주문',
      expectAnyText: ['45000', '45,000'],
    });

    // 빈 목록은 거부한다
    const empty = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectAnyText: [] }\n`));
    expect(empty.issues.some((issue) => issue.startsWith('workflow.pageChecks.0.expectAnyText'))).toBe(true);
    // 5개까지 받는다
    const tooMany = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectAnyText: [a, b, c, d, e, f] }\n`));
    expect(tooMany.issues).toEqual(['workflow.pageChecks.0.expectAnyText: expectAnyText는 최대 5개까지 쓸 수 있습니다']);
  });

  it('expectAllText는 1~5개의 문구를 받는다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /orders, expectAllText: [김민수, 이영희] }\n`);
    expect(spec.workflow?.pageChecks?.[0]).toMatchObject({ path: '/orders', expectAllText: ['김민수', '이영희'] });
    const empty = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectAllText: [] }\n`));
    expect(empty.issues.some((issue) => issue.startsWith('workflow.pageChecks.0.expectAllText'))).toBe(true);
    const tooMany = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, expectAllText: [a, b, c, d, e, f] }\n`));
    expect(tooMany.issues).toEqual(['workflow.pageChecks.0.expectAllText: expectAllText는 최대 5개까지 쓸 수 있습니다']);
  });

  it('뷰포트는 크기 객체나 mobile·tablet·desktop 이름으로 적고 파싱 뒤에는 항상 크기 객체로 맞춘다', () => {
    const viewport = (value: string) =>
      parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, viewport: ${value} }\n`).workflow?.pageChecks?.[0]
        ?.viewport;
    expect(viewport('mobile')).toEqual({ width: 375, height: 812 });
    expect(viewport('tablet')).toEqual({ width: 768, height: 1024 });
    expect(viewport('desktop')).toEqual({ width: 1280, height: 800 });
    // 크기 객체는 그대로 남는다
    expect(viewport('{ width: 390, height: 844 }')).toEqual({ width: 390, height: 844 });
    expect(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, mode: browser, viewport: phone }\n`)).toThrow(SpecError);
    // http 모드에서는 이름이든 객체든 쓸 수 없다
    const http = captureError(() => parseSpec(`${ORDERS_SPEC}workflow:\n  pageChecks:\n    - { service: web, path: /, viewport: mobile }\n`));
    expect(http.issues).toEqual(['workflow.pageChecks.0.viewport: viewport는 mode: browser에서만 쓸 수 있습니다']);
  });

  it('network.egress는 호스트 문자열과 평문 HTTP 경로·메서드 규칙을 함께 받는다', () => {
    const spec = parseSpec(`${ORDERS_SPEC}network:
  egress:
    - api.slack.com
    - host: audit.example.com
      methods: [POST]
      paths: ["/events/*"]
    - host: readonly.example.com
`);
    expect(spec.network?.egress).toEqual([
      'api.slack.com',
      { host: 'audit.example.com', methods: ['POST'], paths: ['/events/*'] },
      { host: 'readonly.example.com', methods: ['GET', 'HEAD'], paths: ['/**'] },
    ]);

    expect(() => parseSpec(`${ORDERS_SPEC}network:\n  egress: [127.0.0.1]\n`)).toThrow(SpecError);
    expect(() => parseSpec(`${ORDERS_SPEC}network:\n  egress:\n    - { host: api.example.com, paths: [users] }\n`)).toThrow(SpecError);
  });

  it('external 서비스에는 browser 미리보기를 쓸 수 없다', () => {
    const source = `
version: 1
name: x
services:
  users: { source: external, baseUrl: https://a.example.com, preview: browser }
`;
    expect(() => parseSpec(source)).toThrow(SpecError);
  });

  it('contract.propertyChecks를 읽고 기본은 꺼짐(없음)이다', () => {
    const base = `
version: 1
name: x
services:
  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi, contract: { extract: /openapi.json%PROPS% } }
`;
    expect((parseSpec(base.replace('%PROPS%', '')).services.api as { contract?: Record<string, unknown> }).contract).toEqual({ extract: '/openapi.json' });
    const on = parseSpec(base.replace('%PROPS%', ', propertyChecks: { enabled: true, maxOperations: 30, maxRequests: 100, timeoutMs: 20000, seed: 42 }'));
    expect((on.services.api as { contract?: Record<string, unknown> }).contract).toEqual({
      extract: '/openapi.json',
      propertyChecks: { enabled: true, maxOperations: 30, maxRequests: 100, timeoutMs: 20000, seed: 42 },
    });
    const minimal = parseSpec(base.replace('%PROPS%', ', propertyChecks: { enabled: true }'));
    expect((minimal.services.api as { contract?: Record<string, unknown> }).contract).toEqual({ extract: '/openapi.json', propertyChecks: { enabled: true } });
  });

  it('propertyChecks의 상한을 넘기거나 형이 틀리면 거부한다', () => {
    const base = `
version: 1
name: x
services:
  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi, contract: { extract: /openapi.json, propertyChecks: %PROPS% } }
`;
    for (const props of ['{ enabled: true, maxOperations: 101 }', '{ enabled: true, maxRequests: 501 }', '{ enabled: true, maxOperations: 0 }', '{ enabled: true, timeoutMs: 100 }', '{ enabled: true, seed: -1 }', '{ enabled: "yes" }']) {
      const error = captureError(() => parseSpec(base.replace('%PROPS%', props)));
      expect(error.issues.some((issue) => issue.startsWith('services.api.contract.propertyChecks')), props).toBe(true);
    }
  });

  it('다른 호스트를 가리킬 수 있는 "//" 경로를 거부한다', () => {
    const source = `
version: 1
name: x
services:
  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi, contract: { extract: //evil.example/openapi.json } }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.some((issue) => issue.startsWith('services.api.contract.extract'))).toBe(true);
  });

  it('문제가 있는 필드 경로를 알려준다', () => {
    const source = `
version: 1
name: x
services:
  web: { source: managed, template: nextjs, path: web, preview: browser }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.some((issue) => issue.startsWith('services.web.port'))).toBe(true);
  });
});

describe('ready.timeoutSeconds 최댓값(#1545)', () => {
  const withTimeout = (value: string) => ORDERS_SPEC.replace('timeoutSeconds: 600', `timeoutSeconds: ${value}`);

  /** 같은 입력을 선언 읽기(parseSpec)와 프로젝트 읽기(loadProject)가 같게 읽는다: 3600은 받고, 그 위·0 이하·소수는 같은 글로 거절한다.
   *  둘 다 Rust 스키마로 검증한다(zod 정의는 타입용, #1347) */
  it('3600초까지만 받고 선언 읽기와 프로젝트 읽기가 같은 입력을 같게 읽는다', async () => {
    for (const value of ['600', '1', '900', '3600']) {
      expect(parseSpec(withTimeout(value)).services.api).toMatchObject({ ready: { timeoutSeconds: Number(value) } });
    }
    for (const value of ['3601', '1000000', '0', '-1', '1.5']) {
      const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
      await writeFile(path.join(dir, 'studio.yaml'), withTimeout(value));
      await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  web: { build: ./web }\n  api: { build: ./api }\n');
      const ts = captureError(() => parseSpec(withTimeout(value)));
      const rust = await loadProject(dir).then(
        () => expect.unreachable(`${value}: Rust가 받았다`),
        (e: unknown) => e as SpecError,
      );
      expect(ts.issues.some((issue) => issue.startsWith('services.api.ready.timeoutSeconds')), `${value}: ${ts.issues.join(' | ')}`).toBe(true);
      expect(rust.issues, value).toEqual(ts.issues);
    }
    const ok = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(path.join(ok, 'studio.yaml'), withTimeout('3600'));
    await writeFile(path.join(ok, 'compose.yaml'), 'services:\n  web: { build: ./web }\n  api: { build: ./api }\n');
    await expect(loadProject(ok)).resolves.toBeDefined();
  });

  it('최댓값을 넘으면 어떤 글로 거절하는지 알려 준다', () => {
    expect(captureError(() => parseSpec(withTimeout('3601'))).issues).toContain('services.api.ready.timeoutSeconds: Too big: expected number to be <=3600');
  });

  /** 상한이 이미 쓰이는 선언을 거절하면 그 프로젝트를 찾지 못한다(처음 600으로 정했다가 orders 예제의 900을 거절해 e2e가 실패했다) */
  it('저장소의 예제 선언은 모두 그대로 읽힌다', async () => {
    const examples = path.resolve(import.meta.dirname, '../../../examples');
    const names = (await readdir(examples, { withFileTypes: true })).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
    const withSpec: string[] = [];
    for (const name of names) {
      const source = await readFile(path.join(examples, name, 'studio.yaml'), 'utf8').catch(() => null);
      if (source === null) continue;
      withSpec.push(name);
      expect(() => parseSpec(source), name).not.toThrow();
    }
    expect(withSpec).toContain('orders');
  });
});

describe('loadProject', () => {
  it('크기 확인 뒤 읽는 사이에 커진 파일도 상한 + 1바이트까지만 읽고 거절한다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    const file = path.join(dir, 'studio.yaml');
    await writeFile(file, `${ORDERS_SPEC}# ${'x'.repeat(4 * 1024 * 1024 + 16)}\n`);
    // stat은 작다고 답하게 한다(확인 뒤에 파일이 커진 것을 흉내 낸다). 읽는 쪽이 따로 상한을 보지 않으면 통과한다
    const handle = await open(file, 'r');
    const proto = Object.getPrototypeOf(handle) as { stat: (...args: unknown[]) => Promise<{ size: number }> };
    await handle.close();
    const original = proto.stat;
    const spy = vi.spyOn(proto, 'stat').mockImplementation(async function (this: unknown, ...args: unknown[]) {
      const stats = await original.apply(this, args);
      return Object.assign(stats, { size: 10 });
    });
    try {
      await expect(loadProject(dir)).rejects.toThrow(/파일이 너무 큽니다/);
    } finally {
      spy.mockRestore();
    }
  });

  it('상한(4MiB)을 넘는 파일은 읽기 전에 거절한다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(path.join(dir, 'studio.yaml'), `${ORDERS_SPEC}# ${'x'.repeat(4 * 1024 * 1024)}\n`);
    await expect(loadProject(dir)).rejects.toThrow(/파일이 너무 큽니다/);
  });

  it('compose에 없는 managed 서비스와 compose에 있는 external 서비스를 잡아낸다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(path.join(dir, 'studio.yaml'), ORDERS_SPEC);
    await writeFile(
      path.join(dir, 'compose.yaml'),
      'services:\n  web: { build: ./web }\n  legacy-users: { image: nginx }\n',
    );

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toHaveLength(2);
    expect(error.issues[0]).toContain('services.api');
    expect(error.issues[1]).toContain('services.legacy-users');
  });

  it('external 볼륨을 샌드박스 공유 캐시 목록으로 모은다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      'version: 1\nname: x\nservices:\n  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi }\n',
    );
    await writeFile(
      path.join(dir, 'compose.yaml'),
      'services:\n  api: { build: ./api }\nvolumes:\n  data:\n  uv-cache: { external: true, name: b-studio-cache-uv }\n  shared: { external: true }\n',
    );

    const project = await loadProject(dir);
    expect(project.sharedVolumes).toEqual(['b-studio-cache-uv', 'shared']);
  });

  it('스냅샷 볼륨은 서비스가 마운트하는 샌드박스 전용 볼륨이어야 한다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  web:
    source: managed
    template: nextjs
    path: web
    port: 3000
    preview: browser
    snapshots:
      - { volume: web-node-modules, key: [pnpm-lock.yaml] }
      - { volume: pnpm-store, key: [pnpm-lock.yaml] }
      - { volume: missing, key: [pnpm-lock.yaml] }
      - { volume: web-next, key: [package.json] }
`,
    );
    await writeFile(
      path.join(dir, 'compose.yaml'),
      `services:
  web:
    build: ./web
    volumes:
      - ./web:/app
      - web-node-modules:/app/node_modules
      - { type: volume, source: pnpm-store, target: /cache/pnpm }
volumes:
  web-node-modules:
  web-next:
  pnpm-store: { external: true, name: b-studio-cache-pnpm }
`,
    );

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual([
      "services.web.snapshots.1.volume: 샌드박스끼리 공유하는 external 볼륨은 스냅샷으로 만들 수 없습니다",
      "services.web.snapshots.2.volume: compose.yaml의 volumes에 'missing'이 없습니다",
      "services.web.snapshots.3.volume: compose.yaml의 web 서비스가 'web-next' 볼륨을 마운트하지 않습니다",
    ]);
  });

  it('데이터베이스는 compose의 부가 서비스여야 하고, depends_on으로 기대는 서비스를 찾는다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
  worker: { source: managed, template: fastapi, path: worker, port: 8000, preview: logs }
databases:
  db: { engine: postgres, database: app, user: app }
`,
    );
    await writeFile(
      path.join(dir, 'compose.yaml'),
      `services:
  web: { build: ./web, depends_on: [api] }
  api: { build: ./api, depends_on: { db: { condition: service_healthy } } }
  worker: { build: ./worker, depends_on: [db] }
  db: { image: postgres:17-alpine }
`,
    );

    const project = await loadProject(dir);
    expect(project.databases).toEqual([['db', { engine: 'postgres', database: 'app', user: 'app', dependents: ['api', 'worker'] }]]);
    // 서비스 선택(ADR-083)의 기본값 계산이 쓰는 원본 depends_on 그래프. compose에 없는 이름은 걸러진다
    expect(project.dependsOn).toEqual({ web: ['api'], api: ['db'], worker: ['db'], db: [] });
  });

  it('자원 한도는 compose 서비스에만 걸 수 있고 docker 메모리 표기를 쓴다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
resources:
  api: { memory: 1536m, cpus: 2 }
  db: { memory: 256m }
  missing: { memory: 1g }
`,
    );
    await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  api: { build: ./api }\n  db: { image: postgres:17-alpine }\n');

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual(['resources.missing: compose.yaml에 같은 이름의 서비스가 없습니다']);

    const bad = captureError(() => parseSpec('version: 1\nname: x\nservices:\n  api: { source: managed, template: t, path: api, port: 1, preview: logs }\nresources:\n  api: { memory: 2GB }\n  db: {}\n'));
    expect(bad.issues.some((issue) => issue.startsWith('resources.api.memory'))).toBe(true);
    expect(bad.issues.some((issue) => issue.startsWith('resources.db'))).toBe(true);
  });

  it('워크플로 테스트와 화면 확인은 관리형 서비스에서만 돌린다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-workflow-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
workflow:
  tests:
    - { name: unit, service: api, command: [./gradlew, test] }
    - { name: db, service: db, command: [pg_isready] }
  pageChecks:
    - { service: web, path: /, expectFromApi: { service: db, path: /api/orders, jsonPath: "$[0].customerName" } }
    - { service: api, path: /, mode: browser, fallbackProbe: { service: db, path: /health } }
  loadChecks:
    - { name: db-load, service: db, method: GET, path: /, concurrent: 2, expect: { p95Ms: 200 } }
`,
    );
    await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  api: { build: ./api }\n  db: { image: postgres:17-alpine }\n');

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual([
      "workflow.tests.1.service: 'db'은(는) source: managed 서비스가 아닙니다",
      "workflow.pageChecks.0.service: 'web'은(는) source: managed 서비스가 아닙니다",
      "workflow.pageChecks.0.expectFromApi.service: 'db'은(는) source: managed 서비스가 아닙니다",
      "workflow.pageChecks.1.fallbackProbe.service: 'db'은(는) source: managed 서비스가 아닙니다",
      "workflow.loadChecks.0.service: 'db'은(는) source: managed 서비스가 아닙니다",
    ]);
  });

  it('자동 페이지 확인은 관리형이면서 nextjs인 서비스에서만 켤 수 있다', async () => {
    const write = async (spec: string): Promise<string> => {
      const dir = await mkdtemp(path.join(tmpdir(), 'spec-autopage-'));
      await writeFile(path.join(dir, 'studio.yaml'), spec);
      await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  web: { build: ./web }\n  api: { build: ./api }\n  db: { image: postgres:17-alpine }\n');
      return dir;
    };
    const spec = (service: string) => `version: 1
name: x
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
workflow:
  autoPageChecks: { service: ${service} }
`;

    // nextjs 서비스면 통과한다
    await expect(loadProject(await write(spec('web')))).resolves.toBeDefined();

    const notNextjs = await loadProject(await write(spec('api'))).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(notNextjs.issues).toEqual([
      "workflow.autoPageChecks.service: 'api'의 템플릿이 spring-boot입니다. app 라우터를 쓰는 Next.js(nextjs) 서비스에서만 자동 페이지 확인을 켤 수 있습니다",
    ]);

    const notManaged = await loadProject(await write(spec('db'))).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(notManaged.issues).toEqual(["workflow.autoPageChecks.service: 'db'은(는) source: managed 서비스가 아닙니다"]);
  });

  it('런타임 공개 URL 자리 표시자를 compose의 environment에서 찾아 publicUrlRefs로 모은다(fix/frontend-backend-url)', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-publicurl-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  frontend: { source: managed, template: nextjs, path: frontend, port: 3000, preview: browser }
  backend: { source: managed, template: spring-boot, path: backend, port: 8080, preview: openapi }
`,
    );
    await writeFile(
      path.join(dir, 'compose.yaml'),
      `services:
  frontend:
    build: ./frontend
    environment:
      NEXT_PUBLIC_API_BASE_URL: "\${b-studio:services.backend.publicUrl}/api"
  backend:
    build: ./backend
`,
    );

    const project = await loadProject(dir);
    expect(project.publicUrlRefs).toEqual([
      { service: 'frontend', envKey: 'NEXT_PUBLIC_API_BASE_URL', template: '${b-studio:services.backend.publicUrl}/api', targetService: 'backend' },
    ]);
  });

  it('공개 URL 자리 표시자가 가리키는 서비스가 managed가 아니면 거부한다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-publicurl-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      'version: 1\nname: x\nservices:\n  frontend: { source: managed, template: nextjs, path: frontend, port: 3000, preview: browser }\n',
    );
    await writeFile(
      path.join(dir, 'compose.yaml'),
      'services:\n  frontend: { build: ./frontend, environment: { NEXT_PUBLIC_API_BASE_URL: "${b-studio:services.backend.publicUrl}" } }\n  backend: { image: nginx }\n',
    );

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual([
      "frontend.environment.NEXT_PUBLIC_API_BASE_URL: ${b-studio:services.backend.publicUrl}이 가리키는 'backend'이(가) source: managed 서비스가 아닙니다",
    ]);
  });

  it('시크릿은 환경 변수 이름으로 적고, 받을 서비스는 compose에 있어야 한다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
secrets:
  PAYMENT_API_KEY: { services: [api], description: 결제 대행사 테스트 키 }
  WEBHOOK_TOKEN: { services: [api, worker] }
`,
    );
    await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual(["secrets.WEBHOOK_TOKEN.services: compose.yaml에 'worker' 서비스가 없습니다"]);

    const bad = captureError(() =>
      parseSpec('version: 1\nname: x\nservices:\n  api: { source: managed, template: t, path: api, port: 1, preview: logs }\nsecrets:\n  payment-key: { services: [api] }\n'),
    );
    expect(bad.issues.some((issue) => issue.startsWith('secrets.payment-key'))).toBe(true);
  });

  it('외부 API 정책의 호출자는 compose 서비스나 studio이고, 인증은 선언한 시크릿을 쓴다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(
      path.join(dir, 'studio.yaml'),
      `version: 1
name: x
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
  legacy-users:
    source: external
    baseUrl: https://users.internal.example.com
    policy:
      allow:
        - { callers: [api, studio], methods: [GET], paths: ["/api/users/*"] }
        - { callers: [worker], methods: [POST] }
      mask: [phone, email]
      auth: { header: Authorization, secret: LEGACY_USERS_TOKEN, prefix: "Bearer " }
  billing:
    source: external
    baseUrl: https://billing.internal.example.com
    policy:
      auth: { header: X-Api-Key, secret: MISSING_TOKEN }
secrets:
  LEGACY_USERS_TOKEN: {}
  UNUSED_TOKEN: {}
`,
    );
    await writeFile(path.join(dir, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');

    const error = await loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
    expect(error.issues).toEqual([
      "services.legacy-users.policy.allow.1.callers: 'worker'은(는) compose.yaml의 서비스도 studio도 아닙니다",
      "services.billing.policy.auth.secret: secrets에 'MISSING_TOKEN'이 없습니다",
      'secrets.UNUSED_TOKEN: 받을 서비스(services)나 외부 API 인증(policy.auth)에 쓰이지 않습니다',
    ]);

    expect(parseSpec('version: 1\nname: x\nservices:\n  users: { source: external, baseUrl: "https://users.example.com" }\n').services.users).toMatchObject({
      policy: { mask: [], maskPatterns: [] },
    });
    // 인증 시크릿은 edge 컨테이너 환경에 그 이름으로 들어간다. edge 설정·Node·로더가 읽는 이름과 겹치면 그 값을 시크릿이 덮는다(#1018)
    for (const name of ['EDGE_EGRESS', 'EDGE_SOMETHING_NEW', 'NODE_OPTIONS', 'LD_PRELOAD', 'PATH', 'HTTPS_PROXY']) {
      const reserved = captureError(() =>
        parseSpec(`version: 1\nname: x\nservices:\n  users:\n    source: external\n    baseUrl: "https://users.example.com"\n    policy:\n      auth: { header: X-Api-Key, secret: ${name} }\n`),
      );
      expect(reserved.issues, name).toEqual([`services.users.policy.auth.secret: '${name}'은(는) edge 프록시가 쓰는 환경 변수 이름과 겹칩니다. 다른 이름을 쓰세요`]);
    }
    expect(
      parseSpec('version: 1\nname: x\nservices:\n  users:\n    source: external\n    baseUrl: "https://users.example.com"\n    policy:\n      auth: { header: X-Api-Key, secret: NODEJS_TOKEN }\n').services.users,
    ).toMatchObject({ policy: { auth: { secret: 'NODEJS_TOKEN' } } });
    const ftp = captureError(() => parseSpec('version: 1\nname: x\nservices:\n  users: { source: external, baseUrl: "ftp://users.example.com" }\n'));
    expect(ftp.issues[0]).toMatch(/^services\.users\.baseUrl/);
    const credentials = captureError(() => parseSpec('version: 1\nname: x\nservices:\n  users: { source: external, baseUrl: "https://svc:pw@users.example.com" }\n'));
    expect(credentials.issues).toEqual(['services.users.baseUrl: 주소에 자격 증명을 넣지 말고 policy.auth와 secrets를 쓰세요']);
  });

  it('외부 접속 허용 목록은 호스트 이름만 받는다', () => {
    const spec = parseSpec('version: 1\nname: x\nservices:\n  api: { source: managed, template: t, path: api, port: 1, preview: logs }\nnetwork:\n  egress: [api.slack.com, "*.internal-mirror.example.com"]\n');
    expect(spec.network?.egress).toEqual(['api.slack.com', '*.internal-mirror.example.com']);

    const error = captureError(() =>
      parseSpec('version: 1\nname: x\nservices:\n  api: { source: managed, template: t, path: api, port: 1, preview: logs }\nnetwork:\n  egress: [10.0.0.5, "db.prod:5432"]\n'),
    );
    expect(error.issues.filter((issue) => issue.startsWith('network.egress'))).toHaveLength(2);
  });

  it('SQL에 들어가는 데이터베이스 이름과 사용자는 식별자만 허용한다', () => {
    const source = `
version: 1
name: x
services:
  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi }
databases:
  db: { engine: postgres, database: 'app"; DROP DATABASE x; --', user: app }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.some((issue) => issue.startsWith('databases.db.database'))).toBe(true);
  });

  it('스냅샷 키는 서비스 폴더 밖을 가리킬 수 없다', () => {
    const source = `
version: 1
name: x
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser, snapshots: [{ volume: nm, key: [../secrets.env, /etc/passwd] }] }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.filter((issue) => issue.startsWith('services.web.snapshots.0.key'))).toHaveLength(2);
  });

  it('includes는 서비스 폴더 밖 경로도 받는다(ADR-139, 도그푸딩 마찰 119)', () => {
    const source = `
version: 1
name: x
services:
  commerce: { source: managed, template: spring-boot, path: commerce, port: 8080, preview: openapi, includes: [media] }
`;
    const spec = parseSpec(source);
    expect(spec.services.commerce).toMatchObject({ includes: ['media'] });
  });

  it('includes도 ".."나 절대 경로는 받지 않는다(스냅샷 키와 같은 규칙)', () => {
    const source = `
version: 1
name: x
services:
  commerce: { source: managed, template: spring-boot, path: commerce, port: 8080, preview: openapi, includes: [../etc/passwd, /etc/passwd] }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.filter((issue) => issue.startsWith('services.commerce.includes'))).toHaveLength(2);
  });

  it('includes는 셸 메타문자가 섞인 값을 받지 않는다(보안 검토, 다그푸딩 마찰 135 — 세션 중 에이전트가 고칠 수 있는 값이 테스트 보고서 수거의 sh -c 문자열에 들어간다)', () => {
    const source = `
version: 1
name: x
services:
  commerce: { source: managed, template: spring-boot, path: commerce, port: 8080, preview: openapi, includes: ["media; rm -rf /", "media \`whoami\`", "media $(whoami)", "media && echo pwned", "media | cat /etc/passwd", "media 2"] }
`;
    const error = captureError(() => parseSpec(source));
    expect(error.issues.filter((issue) => issue.startsWith('services.commerce.includes'))).toHaveLength(6);
  });

  it('includes를 생략하면 undefined다(기존 studio.yaml과 호환)', () => {
    const source = `
version: 1
name: x
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
`;
    const web = parseSpec(source).services.web;
    expect(web?.source === 'managed' ? web.includes : undefined).toBeUndefined();
  });
});

function captureError(fn: () => unknown): SpecError {
  try {
    fn();
  } catch (error) {
    if (error instanceof SpecError) return error;
    throw error;
  }
  return expect.unreachable('SpecError가 발생해야 합니다');
}

describe('loadProject: 프로젝트 폴더 밖의 파일은 읽지 않는다 (ADR-159)', () => {
  const API_SPEC = 'version: 1\nname: x\nservices:\n  api: { source: managed, template: fastapi, path: api, port: 8000, preview: openapi }\n';
  const API_COMPOSE = 'services:\n  api: { build: ./api }\n';
  // YAML로 읽으면 문법 오류가 나는 내용. yaml 라이브러리의 오류 문구는 문제 줄을 그대로 싣는다
  const OUTSIDE = 'token: TOP-SECRET-HOST-CONTENT\n  bad: [indent\n';

  async function failure(dir: string): Promise<SpecError> {
    return loadProject(dir).then(
      () => expect.unreachable(),
      (e: unknown) => e as SpecError,
    );
  }

  it('compose가 상위 폴더나 절대 경로를 가리키면 그 파일을 열지 않고 거절한다', async () => {
    const parent = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    const dir = path.join(parent, 'project');
    await mkdir(dir);
    await writeFile(path.join(parent, 'outside.yaml'), OUTSIDE);

    for (const compose of ['../outside.yaml', path.join(parent, 'outside.yaml')]) {
      await writeFile(path.join(dir, 'studio.yaml'), `${API_SPEC}compose: ${JSON.stringify(compose)}\n`);
      const error = await failure(dir);
      expect(error).toBeInstanceOf(SpecError);
      expect(error.message).toContain('프로젝트 폴더 안의 경로만');
      expect(error.message).not.toContain('TOP-SECRET-HOST-CONTENT');
    }
  });

  it('studio.yaml이나 compose 파일이 프로젝트 밖을 가리키는 링크면 읽지 않는다', async () => {
    const parent = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    const dir = path.join(parent, 'project');
    await mkdir(dir);
    await writeFile(path.join(parent, 'outside.yaml'), OUTSIDE);

    await symlink(path.join(parent, 'outside.yaml'), path.join(dir, 'studio.yaml'));
    const specError = await failure(dir);
    expect(specError.message).toContain('프로젝트 폴더 밖을 가리키는 링크');
    expect(specError.message).not.toContain('TOP-SECRET-HOST-CONTENT');

    const second = path.join(parent, 'project2');
    await mkdir(second);
    await writeFile(path.join(second, 'studio.yaml'), API_SPEC);
    await symlink(path.join(parent, 'outside.yaml'), path.join(second, 'compose.yaml'));
    const composeError = await failure(second);
    expect(composeError.message).toContain('프로젝트 폴더 밖을 가리키는 링크');
    expect(composeError.message).not.toContain('TOP-SECRET-HOST-CONTENT');
  });

  it('프로젝트 안의 다른 파일을 가리키는 링크와 하위 폴더의 compose는 그대로 읽는다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await mkdir(path.join(dir, 'infra'));
    await writeFile(path.join(dir, 'infra', 'compose.dev.yaml'), API_COMPOSE);
    await symlink(path.join(dir, 'infra', 'compose.dev.yaml'), path.join(dir, 'compose.yaml'));
    await writeFile(path.join(dir, 'studio.yaml'), API_SPEC);
    expect((await loadProject(dir)).composeServices).toEqual(['api']);

    await writeFile(path.join(dir, 'studio.yaml'), `${API_SPEC}compose: infra/compose.dev.yaml\n`);
    expect((await loadProject(dir)).composeServices).toEqual(['api']);
  });

  it('설정 파일 자리에 폴더가 있으면 일반 파일이 아니라고 알린다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(path.join(dir, 'studio.yaml'), API_SPEC);
    await mkdir(path.join(dir, 'compose.yaml'));
    const error = await failure(dir);
    expect(error).toBeInstanceOf(SpecError);
    expect(error.message).toContain('compose.yaml: 일반 파일이 아닙니다');
  });

  it('YAML 문법 오류는 위치만 알리고 파일 내용을 싣지 않는다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'spec-test-'));
    await writeFile(path.join(dir, 'studio.yaml'), OUTSIDE);
    const specError = await failure(dir);
    expect(specError).toBeInstanceOf(SpecError);
    expect(specError.message).toMatch(/studio\.yaml의 YAML 문법이 올바르지 않습니다\(\d+번째 줄 \d+번째 칸\)/);
    expect(specError.message).not.toContain('TOP-SECRET-HOST-CONTENT');

    await writeFile(path.join(dir, 'studio.yaml'), API_SPEC);
    await writeFile(path.join(dir, 'compose.yaml'), OUTSIDE);
    const composeError = await failure(dir);
    expect(composeError.message).toContain('compose.yaml의 YAML 문법이 올바르지 않습니다');
    expect(composeError.message).not.toContain('TOP-SECRET-HOST-CONTENT');
  });
});
