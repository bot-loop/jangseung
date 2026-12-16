/**
 * 세션 만들기의 읽기 단계 벡터 생성기(ADR-261, #1536). 기대값은 진짜 TS가 만든다. 손으로 쓰지 않는다.
 *
 * 한 파일(create-reads-vectors.json)에 여섯 묶음을 얼린다. Rust(tests/engine_create_reads.rs)가 같은 입력으로 같은 결과를 내는지 견준다.
 *  1. modelDefaults   `newSessionModel`(new-session.ts, model-defaults.ts): 파일·요청의 조합
 *  2. serviceSelection `serviceSelectionFor`·`computeOffServices`(service-selection.ts): 저장된 선택의 갈래. `isDefault`가 거짓이면 Node가 파일을 다시 쓰므로 Rust는 "모름"이어야 한다
 *  3. repository      `describeRepository`(sessions.ts)를 저장소 정보를 흉내 낸 가짜 저장소로: 원격 주소 읽기·토큰·작성 페이지 주소
 *  4. git             진짜 `CheckpointStore.clone`으로 만든 작업 복사본에서 `describeRepository`·`initialGitMemory`(sessions.ts)
 *  5. snapshot        `register_session` 콜백의 스냅샷(`projectViews` 포함)과 저장 파일 본문(`persistedBody`, `splitPersisted`)
 *  6. preflight       `assertBackendReady`·`preflightClaudeCode`(가짜 `claude` 스크립트)
 *
 * `describeRepository`·`initialGitMemory`·`projectViews`·`persistedBody`와 스냅샷 객체는 `sessions.ts` 안에 있어 따로 부를 수 없다. 그 줄들을 아래에 그대로 옮겼다.
 * 옮긴 줄이 `sessions.ts`와 갈라지지 않게 시작할 때 핵심 줄이 `sessions.ts`에 글자 그대로 있는지 확인하고 아니면 멈춘다(`DRIFT_GUARD`).
 *
 * 흔들리는 값은 자리표시자로 바꾼다: 임시 경로(`<SRC>`·`<HOME>`·`<ROOT>`·`<BIN>`), 40자리 sha(`<SHA>`). 시각·pid·세션 id·미리보기 토큰은 입력으로 고정한다(조립은 입력의 순수 함수다).
 * 대소문자만 다른 이름·유니코드 정규화에 기대는 사례는 쓰지 않는다. Rust가 "모름"을 돌려줘야 하는 사례는 `rustUnknown: true`를 단다(Node의 답은 참고로만 적는다).
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-create-reads-vectors.ts
 * 진짜 `gh`·`claude`·docker·모델·GitHub를 부르지 않는다: PATH를 임시 폴더로 바꾸고 시작할 때 `gh`·`claude`·`docker`가 PATH에 없는지 확인해 아니면 멈춘다. HOME·git 전역 설정도 임시 폴더다.
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

const HERE = import.meta.dirname;
const OUT = process.env.VECTOR_OUT ?? path.join(HERE, 'create-reads-vectors.json');
const SESSIONS_TS = path.join(HERE, '../../../../apps/studio/lib/server/sessions.ts');

// ── 임시 세계: 환경을 통째로 정한다 ───────────────────────────────────
const world = realpathSync(mkdtempSync(path.join(tmpdir(), 'crvec-')));
const homeDir = path.join(world, 'home');
const binDir = path.join(world, 'bin');
for (const dir of [homeDir, binDir]) mkdirSync(dir, { recursive: true });
writeFileSync(path.join(homeDir, '.gitconfig'), '[user]\n\tname = Fixture User\n\temail = fixture@example.invalid\n[init]\n\tdefaultBranch = main\n');
for (const key of Object.keys(process.env)) delete process.env[key];
const BASE_PATH = `${binDir}:/usr/bin:/bin`;
Object.assign(process.env, { PATH: BASE_PATH, HOME: homeDir, LC_ALL: 'C', GIT_CONFIG_NOSYSTEM: '1' });
for (const tool of ['gh', 'claude', 'docker']) {
  const found = spawnSync('sh', ['-c', `command -v ${tool}`], { env: process.env, encoding: 'utf8' }).stdout.trim();
  if (found) {
    console.error(`PATH에 ${tool}이(가) 있습니다(${found}). 진짜 도구를 부를 수 있어 멈춥니다`);
    process.exit(1);
  }
}

// ── 드리프트 보호: 옮긴 줄이 sessions.ts에 있는가 ─────────────────────
const sessionsSource = readFileSync(SESSIONS_TS, 'utf8');
const DRIFT_GUARD = [
  // describeRepository
  'async function describeRepository(store: CheckpointStore, sourceDirtyFiles: number): Promise<RepositoryView | undefined> {',
  '  const info = await store.repository();',
  '  if (!info) return undefined;',
  '  const remote = parseRemote(info.remoteUrl);',
  '  const token = await repositoryPullRequestToken(remote);',
  '    compareUrl: compareUrl(remote, info.pullRequestBase ?? info.base, info.branch),',
  '    canCreatePullRequest: canCreatePullRequest(remote, process.env, token),',
  "  if (remote.kind !== 'github' && remote.kind !== 'gitea') return undefined;",
  "  return cachedRepositoryToken(remote.kind, { allowGhCli: localFolderAllowed() });",
  // initialGitMemory
  'async function initialGitMemory(checkpoints: CheckpointStore): Promise<RememberedGit | undefined> {',
  '  const read = await checkpoints.headState().then((state) => state, () => undefined);',
  '  if (!read?.head || !read.branch) return undefined;',
  '  return decideInitialMemory(read, origin);',
  // projectViews
  "    experimental: experimentalEnabled(),",
  "    ...(terminal ? { terminalMode: sessionTerminalMode() } : {}),",
  "      state: offManaged.has(name) ? 'off' : state,",
  "      hasContract: Boolean(service.contract),",
  "        ? service.policy.allow.map((rule) => `${rule.callers.join(', ')}: ${rule.methods.join('/')} ${rule.paths.join(', ')}`)",
  "        : ['모든 호출자: GET/HEAD'],",
  "      authenticated: Boolean(service.policy.auth),",
  // 스냅샷 객체(register_session)
  "            status: lazy ? 'idle' : 'starting',",
  "            ...projectViews(project, lazy ? 'stopped' : 'starting', project.offServices),",
  "            checkpoints: [firstCheckpoint],",
  // persistedBody
  '    owner: { pid: process.pid },',
  "    sandbox: { id: session.sandbox.id, provider: session.provider },",
  '    previewToken: session.previewToken,',
  '    git: session.git,',
  '    ...(session.gatedCheckpoints && session.gatedCheckpoints.length > 0 ? { gatedCheckpoints: session.gatedCheckpoints } : {}),',
  // 새 세션의 값
  "          previewToken: randomBytes(16).toString('hex'),",
  '          demoIndex: 0,',
  // 서비스 선택
  '  project.offServices = computeOffServices(project, selected);',
  "  if (!resolved.isDefault) await writeServiceSelection(projectId, resolved.selected, serviceSelectionStateDir(), project.composeServices);",
  // assertBackendReady 호출
  '      check_backend_ready: () => assertBackendReady(backend, project.root),',
];
for (const line of DRIFT_GUARD) {
  if (!sessionsSource.includes(line)) {
    console.error(`sessions.ts에서 옮긴 줄을 찾지 못해 멈춥니다(생성기를 sessions.ts에 맞춰 고치세요): ${line}`);
    process.exit(1);
  }
}

// 가져오기는 환경을 정한 뒤에 한다(모듈이 시작할 때 환경을 읽는 곳이 있다)
const { loadProject } = await import('../../../../packages/spec/src/index');
const { CheckpointStore, parseRemote, compareUrl, canCreatePullRequest, preflightClaudeCode, experimentalEnabled } = await import('../../../../packages/agent/src/index');
const { generatedFilePaths, overlayGeneratedFiles } = await import('../../../../apps/studio/lib/server/project-registry');
const { newSessionModel } = await import('../../../../apps/studio/lib/server/new-session');
const { resetProjectModelDefaultsCache } = await import('../../../../apps/studio/lib/server/model-defaults');
const { serviceSelectionFor, computeOffServices } = await import('../../../../apps/studio/lib/server/service-selection');
const { cachedRepositoryToken, localFolderAllowed, clearRepositoryTokenCache } = await import('../../../../apps/studio/lib/server/repo-token');
const { decideInitialMemory } = await import('../../../../apps/studio/lib/server/session-git-realign');
const { splitPersisted } = await import('../../../../apps/studio/lib/server/session-store');
const { sessionTerminalAllowed } = await import('../../../../apps/studio/lib/server/terminal-allowed');
const { sessionTerminalMode } = await import('../../../../apps/studio/lib/server/session-terminal');
const { assertBackendReady } = await import('../../../../apps/studio/lib/server/sessions');

// ── 환경 바꾸기: 사례가 쓰는 키만 지우고 다시 정한다 ──────────────────
const MANAGED_KEYS = [
  'JANGSEUNG_AUTH', 'JANGSEUNG_AUTH_PROXY_SECRET', 'JANGSEUNG_AUTH_SECRET', 'JANGSEUNG_GITHUB_TOKEN', 'JANGSEUNG_GITEA_TOKEN', 'JANGSEUNG_GITLAB_TOKEN', 'JANGSEUNG_GIT_PROVIDER',
  'JANGSEUNG_MODEL_DEFAULTS_FILE', 'JANGSEUNG_PROJECTS_STATE_DIR', 'JANGSEUNG_TERMINAL', 'JANGSEUNG_EXPERIMENTAL', 'JANGSEUNG_SERVER_TERMINAL', 'JANGSEUNG_MODE', 'JANGSEUNG_BACKENDS', 'FAKE_FLAG',
];
function setEnv(extra: Record<string, string> = {}, pathValue = BASE_PATH): void {
  for (const key of MANAGED_KEYS) delete process.env[key];
  Object.assign(process.env, { PATH: pathValue, HOME: homeDir }, extra);
  clearRepositoryTokenCache();
  resetProjectModelDefaultsCache();
}
const PROXY_SECRET = 'P'.repeat(32);

// ───────────────────────── 1. 모델·노력 기본값 ─────────────────────────
type FileSpec = { kind: 'missing' } | { kind: 'text'; text: string } | { kind: 'bytes'; base64: string } | { kind: 'dir' };
interface ModelCase {
  name: string;
  /** `env`: JANGSEUNG_MODEL_DEFAULTS_FILE에 둔다. `home`: 환경 변수 없이 HOME 아래 기본 자리에 둔다 */
  place: 'env' | 'home';
  file: FileSpec;
  projectId: string;
  backend: string;
  request: string | null;
  rustUnknown?: boolean;
}
const modelCases: ModelCase[] = [
  { name: '파일 없음', place: 'env', file: { kind: 'missing' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '기억한 모델', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': 'opus', 'demo:claude-code:effort': 'high' }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '요청이 기억을 이긴다', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': 'opus' }) }, projectId: 'demo', backend: 'claude-code', request: 'sonnet' },
  { name: '빈 요청은 기억으로 돌아가지 않는다', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': 'opus', 'demo:claude-code:effort': 'low' }) }, projectId: 'demo', backend: 'claude-code', request: '' },
  { name: '기억이 빈 글자(기본)', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': '', 'demo:claude-code:effort': '' }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '노력만 기억', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code:effort': 'medium' }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '다른 프로젝트·백엔드는 맞지 않는다', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'other:claude-code': 'opus', 'demo:codex': 'gpt', 'demo:api': 'x' }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: 'codex 백엔드', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:codex': 'gpt-5', 'demo:codex:effort': 'high' }) }, projectId: 'demo', backend: 'codex', request: null },
  { name: 'api 백엔드', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:api': 'router' }) }, projectId: 'demo', backend: 'api', request: null },
  { name: '글자가 아닌 값은 버린다', place: 'env', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': 5, 'demo:claude-code:effort': ['high'] }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '깨진 JSON은 빈 표', place: 'env', file: { kind: 'text', text: '{"demo:claude-code": "opus"' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '빈 파일은 빈 표', place: 'env', file: { kind: 'text', text: '' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '배열 JSON은 빈 표', place: 'env', file: { kind: 'text', text: '["demo:claude-code"]' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: 'null JSON은 빈 표', place: 'env', file: { kind: 'text', text: 'null' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '같은 키가 둘이면 뒤가 이긴다', place: 'env', file: { kind: 'text', text: '{"demo:claude-code":"first","demo:claude-code":"second"}' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: 'BOM이 붙은 파일은 JSON이 아니다', place: 'env', file: { kind: 'text', text: '\uFEFF{"demo:claude-code":"opus"}' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '폴더가 있는 자리는 빈 표', place: 'env', file: { kind: 'dir' }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '기본 자리는 HOME 아래', place: 'home', file: { kind: 'text', text: JSON.stringify({ 'demo:claude-code': 'from-home' }) }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '잘못된 UTF-8 한 바이트는 U+FFFD', place: 'env', file: { kind: 'bytes', base64: Buffer.concat([Buffer.from('{"demo:claude-code":"a'), Buffer.from([0xff]), Buffer.from('b"}')]).toString('base64') }, projectId: 'demo', backend: 'claude-code', request: null },
  { name: '짝 없는 서로게이트 이스케이프는 모름', place: 'env', file: { kind: 'text', text: '{"demo:claude-code":"a\\ud800b"}' }, projectId: 'demo', backend: 'claude-code', request: null, rustUnknown: true },
  { name: 'commandcode는 모델 목록을 읽어야 해서 모름', place: 'env', file: { kind: 'missing' }, projectId: 'demo', backend: 'commandcode', request: null, rustUnknown: true },
  { name: 'opencode는 모델 목록을 읽어야 해서 모름', place: 'env', file: { kind: 'missing' }, projectId: 'demo', backend: 'opencode', request: null, rustUnknown: true },
];
const modelResults: unknown[] = [];
for (const [index, testCase] of modelCases.entries()) {
  const dir = path.join(world, `model-${index}`);
  mkdirSync(dir, { recursive: true });
  const file = testCase.place === 'home' ? path.join(homeDir, '.cache/b-studio/model-defaults.json') : path.join(dir, 'model-defaults.json');
  rmSync(file, { force: true, recursive: true });
  if (testCase.file.kind === 'text') {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, testCase.file.text);
  } else if (testCase.file.kind === 'bytes') {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, Buffer.from(testCase.file.base64, 'base64'));
  } else if (testCase.file.kind === 'dir') {
    mkdirSync(file, { recursive: true });
  }
  setEnv(testCase.place === 'env' ? { JANGSEUNG_MODEL_DEFAULTS_FILE: file } : {});
  // Rust가 모른다고 답할 사례는 Node의 답을 적지 않는다(짝 없는 서로게이트는 JSON 파일로 옮길 수 없고, commandcode·opencode는 CLI를 실행할 수 있다)
  const expected: unknown = testCase.rustUnknown ? null : await newSessionModel(testCase.projectId, testCase.backend as never, testCase.request ?? undefined);
  rmSync(file, { force: true, recursive: true });
  modelResults.push({ ...testCase, expected });
}

// ───────────────────────── 프로젝트 모양(2·5가 함께 쓴다) ─────────────────────────
const STUDIO_YAML = `version: 1
name: demo
services:
  web:
    source: managed
    template: nextjs
    path: web
    port: 3000
    preview: browser
    ready: { path: /, timeoutSeconds: 20 }
  api:
    source: managed
    template: spring
    path: api
    port: 8080
    preview: openapi
    contract: { extract: /v3/api-docs }
  payments:
    source: external
    baseUrl: https://pay.example.com
    policy:
      allow:
        - callers: [api]
          methods: [GET, POST]
          paths: [/v1/**]
        - callers: [studio, web]
          methods: [GET]
      mask: [card.number]
      maskPatterns: [card, email]
  ledger:
    source: external
    baseUrl: https://ledger.example.com
`;
const COMPOSE_YAML = `services:
  web:
    image: busybox:1.37
    command: ["sleep", "3600"]
    depends_on: [api]
  api:
    image: busybox:1.37
    command: ["sleep", "3600"]
    depends_on: [db]
  db:
    image: busybox:1.37
    command: ["sleep", "3600"]
  cache:
    image: busybox:1.37
    command: ["sleep", "3600"]
`;
const PROJECT_FILES: Record<string, string> = { 'studio.yaml': STUDIO_YAML, 'compose.yaml': COMPOSE_YAML, 'web/readme.txt': '웹\n', 'api/readme.txt': 'api\n' };
function writeProject(root: string, files: Record<string, string> = PROJECT_FILES): void {
  for (const [name, text] of Object.entries(files)) {
    const target = path.join(root, name);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
}
const projectDir = path.join(world, 'project');
writeProject(projectDir);
const project = await loadProject(projectDir);

// ───────────────────────── 2. 서비스 선택(읽기 갈래) ─────────────────────────
interface SelectionCase {
  name: string;
  saved: FileSpec;
}
const ALL = ['api', 'cache', 'db', 'web'];
const selectionCases: SelectionCase[] = [
  { name: '저장한 선택 없음', saved: { kind: 'missing' } },
  { name: '저장한 선택이 있다(Node는 파일을 다시 쓴다)', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: ['web', 'api', 'db'], known: ALL, updatedAt: 'x' }) } },
  { name: 'known 없는 옛 파일', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: ['web'], updatedAt: 'x' }) } },
  { name: 'compose에 없는 이름만 있으면 기본값', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: ['ghost'], updatedAt: 'x' }) } },
  { name: '선택은 비었고 known이 전부면 기본값', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: [], known: ALL, updatedAt: 'x' }) } },
  { name: '선택은 비었고 known에 없는 서비스가 있으면 켠다(다시 쓴다)', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: [], known: ['web'], updatedAt: 'x' }) } },
  { name: '글자가 아닌 항목은 버린다', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: [1, null, 'ghost'], known: ALL }) } },
  { name: 'known이 빈 배열이면 전부 새 서비스', saved: { kind: 'text', text: JSON.stringify({ version: 1, selected: [], known: [] }) } },
  { name: 'selected가 배열이 아니면 기본값', saved: { kind: 'text', text: JSON.stringify({ selected: 'web' }) } },
  { name: '깨진 JSON은 기본값', saved: { kind: 'text', text: '{"selected": ["web"' } },
  { name: '빈 파일은 기본값', saved: { kind: 'text', text: '' } },
  { name: 'null JSON은 기본값', saved: { kind: 'text', text: 'null' } },
  { name: '배열 JSON은 기본값', saved: { kind: 'text', text: '["web"]' } },
  { name: '폴더가 있는 자리는 기본값', saved: { kind: 'dir' } },
  { name: '짝 없는 서로게이트 이스케이프 이름은 compose에 없어 기본값', saved: { kind: 'text', text: '{"selected":["web\\ud800"]}' } },
];
const selectionResults: unknown[] = [];
for (const [index, testCase] of selectionCases.entries()) {
  const state = path.join(world, `state-${index}`);
  const file = path.join(state, 'demo', 'services.json');
  if (testCase.saved.kind === 'text') {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, testCase.saved.text);
  } else if (testCase.saved.kind === 'dir') {
    mkdirSync(file, { recursive: true });
  }
  setEnv({ JANGSEUNG_PROJECTS_STATE_DIR: state });
  const resolved = await serviceSelectionFor(project, 'demo', state);
  const off = [...computeOffServices(project, new Set(resolved.selected))];
  selectionResults.push({ ...testCase, expected: { isDefault: resolved.isDefault, selected: resolved.selected, off }, rustUnknown: !resolved.isDefault });
}

// ───────────────────────── 3. 저장소 설명(가짜 저장소) ─────────────────────────
// sessions.ts의 `describeRepository`와 `repositoryPullRequestToken`을 그대로 옮겼다(드리프트 보호가 핵심 줄을 확인한다)
async function describeRepository(store: { repository(): Promise<unknown> }, sourceDirtyFiles: number): Promise<Record<string, unknown> | undefined> {
  const info = (await store.repository()) as { remoteUrl: string; base: string; branch: string; subdir?: string; pushedSha?: string; pullRequestUrl?: string; pullRequestBase?: string } | undefined;
  if (!info) return undefined;
  const remote = parseRemote(info.remoteUrl);
  const token = await repositoryPullRequestToken(remote);
  return {
    remote: remote.display,
    kind: remote.kind,
    base: info.base,
    branch: info.branch,
    subdir: info.subdir,
    sourceDirtyFiles,
    pushedSha: info.pushedSha,
    pullRequestUrl: info.pullRequestUrl,
    compareUrl: compareUrl(remote, info.pullRequestBase ?? info.base, info.branch),
    canCreatePullRequest: canCreatePullRequest(remote, process.env, token),
  };
}
async function repositoryPullRequestToken(remote: ReturnType<typeof parseRemote>): Promise<string | undefined> {
  if (remote.kind !== 'github' && remote.kind !== 'gitea') return undefined;
  return cachedRepositoryToken(remote.kind, { allowGhCli: localFolderAllowed() });
}

interface RepoCase {
  name: string;
  info: Record<string, unknown>;
  dirty?: number;
  env?: Record<string, string>;
  rustUnknown?: boolean;
}
const NONE: Record<string, string> = { JANGSEUNG_AUTH: 'none' };
const PROXY: Record<string, string> = { JANGSEUNG_AUTH: 'proxy', JANGSEUNG_AUTH_PROXY_SECRET: PROXY_SECRET };
const info = (remoteUrl: string, extra: Record<string, unknown> = {}): Record<string, unknown> => ({ remoteUrl, base: 'main', branch: 'b-studio/demo-abc12345', ...extra });
const repoCases: RepoCase[] = [
  { name: 'https github .git', info: info('https://github.com/team/demo.git'), env: PROXY },
  { name: 'https github 토큰 환경 변수(개인 PC)', info: info('https://github.com/team/demo.git'), env: { ...NONE, JANGSEUNG_GITHUB_TOKEN: ' tok ' } },
  { name: 'https github 토큰 없음·인증 서버 방식', info: info('https://github.com/team/demo'), env: PROXY },
  { name: 'https github 공백뿐인 토큰·인증 서버 방식(환경 변수 그대로가 후보)', info: info('https://github.com/team/demo'), env: { ...PROXY, JANGSEUNG_GITHUB_TOKEN: '   ' } },
  { name: 'https github 토큰 없음·개인 PC는 gh를 부른다', info: info('https://github.com/team/demo'), env: NONE, rustUnknown: true },
  { name: 'https github 공백뿐인 토큰·개인 PC는 gh를 부른다', info: info('https://github.com/team/demo'), env: { ...NONE, JANGSEUNG_GITHUB_TOKEN: '  ' }, rustUnknown: true },
  { name: 'https github 인증 설정이 틀리면 Node는 gh를 부르지 않는다(Rust는 모름)', info: info('https://github.com/team/demo'), env: { JANGSEUNG_AUTH: 'bogus' }, rustUnknown: true },
  { name: 'https gitlab.com 토큰', info: info('https://gitlab.com/group/sub/demo.git'), env: { ...PROXY, JANGSEUNG_GITLAB_TOKEN: 'glpat' } },
  { name: 'https gitlab.com 토큰 없음', info: info('https://gitlab.com/group/demo.git'), env: NONE },
  { name: 'gitea는 호스트 종류 설정으로', info: info('https://git.corp.example/team/demo.git'), env: { ...NONE, JANGSEUNG_GIT_PROVIDER: 'gitea', JANGSEUNG_GITEA_TOKEN: 'gt' } },
  { name: 'gitea 토큰 없음은 gh를 부르지 않는다', info: info('https://git.corp.example/team/demo.git'), env: { ...NONE, JANGSEUNG_GIT_PROVIDER: 'gitea' } },
  { name: '호스트 종류를 github로(사내 호스트) 토큰 없음·서버 방식', info: info('https://git.corp.example/team/demo.git'), env: { ...PROXY, JANGSEUNG_GIT_PROVIDER: 'github' } },
  { name: '호스트 종류 값의 대소문자·공백은 맞지 않는다', info: info('https://git.corp.example/team/demo.git'), env: { ...NONE, JANGSEUNG_GIT_PROVIDER: ' GitHub ' } },
  { name: '사내 호스트(종류를 모름)', info: info('https://git.corp.example/team/demo.git'), env: NONE },
  { name: 'ssh:// 주소', info: info('ssh://git@github.com/team/demo.git'), env: { ...PROXY, JANGSEUNG_GITHUB_TOKEN: 't' } },
  { name: 'ssh:// 주소와 포트', info: info('ssh://git@git.corp.example:2222/team/demo.git'), env: { ...NONE, JANGSEUNG_GIT_PROVIDER: 'gitea' } },
  { name: 'scp 꼴 github', info: info('git@github.com:team/demo.git'), env: { ...PROXY, JANGSEUNG_GITHUB_TOKEN: 't' } },
  { name: 'scp 꼴 gitlab', info: info('git@gitlab.com:team/demo.git'), env: NONE },
  { name: 'scp 꼴 사용자 없음', info: info('github.com:team/demo'), env: PROXY },
  { name: '자격 증명이 든 https 주소', info: info('https://user:secret@github.com/team/demo.git'), env: PROXY },
  { name: '호스트에 기본 포트', info: info('https://github.com:443/team/demo.git'), env: PROXY },
  { name: '호스트에 다른 포트', info: info('https://github.com:8443/team/demo.git'), env: PROXY },
  { name: 'http 기본 포트', info: info('http://gitlab.com:80/team/demo.git'), env: NONE },
  { name: '대문자 스킴·호스트', info: info('HTTPS://GitHub.com/Team/Demo.git'), env: PROXY },
  { name: '끝 슬래시와 겹친 슬래시', info: info('https://github.com//team//demo.git/'), env: PROXY },
  { name: '퍼센트 인코딩(공백·한글)', info: info('https://github.com/team/a%20b/%ED%95%9C%EA%B8%80.git'), env: PROXY },
  { name: '퍼센트 인코딩이 틀리면 Node가 던진다', info: info('https://github.com/team/%zz'), env: PROXY, rustUnknown: true },
  { name: '퍼센트로 쓴 잘못된 UTF-8', info: info('https://github.com/team/%C3'), env: PROXY, rustUnknown: true },
  { name: 'ASCII가 아닌 글자가 든 주소는 모름', info: info('https://github.com/한글/demo.git'), env: PROXY, rustUnknown: true },
  { name: 'git:// 주소', info: info('git://github.com/team/demo.git'), env: PROXY },
  { name: 'IPv6 호스트', info: info('https://[::1]:8443/team/demo.git'), env: NONE },
  { name: 'file:// 주소는 로컬', info: info('file:///srv/git/demo.git'), env: NONE },
  { name: '로컬 경로', info: info('/srv/git/demo.git'), env: NONE },
  { name: '윈도우 경로', info: info('C:\\repo\\demo'), env: NONE },
  { name: '기준·PR 정보가 모두 있다', info: info('https://github.com/team/demo.git', { subdir: 'apps/web', pushedSha: 'a'.repeat(40), pullRequestUrl: 'https://github.com/team/demo/pull/7', pullRequestBase: 'develop', remoteSha: 'b'.repeat(40) }), dirty: 3, env: PROXY },
  { name: 'PR 대상이 기준과 다른 브랜치 이름(슬래시·특수문자)', info: info('https://gitlab.com/team/demo.git', { base: 'release/1.0 beta', branch: 'b-studio/데모&x=1', pullRequestBase: 'main#1' }), env: NONE },
  { name: 'gitea 작성 주소', info: info('https://git.corp.example/team/demo.git', { base: 'dev', branch: 'feat/a b' }), env: { ...NONE, JANGSEUNG_GIT_PROVIDER: 'gitea' } },
];
const repoResults: unknown[] = [];
for (const testCase of repoCases) {
  setEnv(testCase.env ?? {});
  let expected: unknown;
  try {
    expected = (await describeRepository({ repository: async () => testCase.info }, testCase.dirty ?? 0)) ?? null;
  } catch (error) {
    expected = { throws: (error as Error).name };
  }
  if ((expected as { throws?: string }).throws && !testCase.rustUnknown) throw new Error(`Node가 던지는 사례는 rustUnknown이어야 합니다: ${testCase.name}`);
  repoResults.push({ ...testCase, expected });
}

// ───────────────────────── 4. 진짜 작업 복사본의 저장소 설명·git 기억 ─────────────────────────
interface Entry {
  path: string;
  content?: string;
}
interface GitFixture {
  name: string;
  entries: Entry[];
  git?: { commit: boolean; branch?: string; origin?: string; detach?: boolean };
  env?: Record<string, string>;
  /** 두 번째 줄: 원본을 만든 뒤 고친다(커밋하지 않은 변경) */
  dirty?: Entry[];
}
const baseEntries: Entry[] = [{ path: 'README.md', content: '# demo\n' }, { path: 'src/main.ts', content: 'export const a = 1;\n' }];
const gitFixtures: GitFixture[] = [
  { name: 'origin-https-github', entries: baseEntries, git: { commit: true, origin: 'https://github.com/team/demo.git' }, env: PROXY },
  { name: 'origin-https-github-token', entries: baseEntries, git: { commit: true, origin: 'https://github.com/team/demo.git' }, env: { ...PROXY, JANGSEUNG_GITHUB_TOKEN: 'tok' } },
  { name: 'origin-scp-gitlab', entries: baseEntries, git: { commit: true, origin: 'git@gitlab.com:team/demo.git', branch: 'trunk' }, env: NONE },
  { name: 'origin-ssh-gitea', entries: baseEntries, git: { commit: true, origin: 'ssh://git@git.corp.example:2222/team/demo.git' }, env: { ...NONE, JANGSEUNG_GIT_PROVIDER: 'gitea', JANGSEUNG_GITEA_TOKEN: 'g' } },
  { name: 'origin-local-path', entries: baseEntries, git: { commit: true, origin: '/srv/git/demo.git' }, env: NONE },
  { name: 'no-origin', entries: baseEntries, git: { commit: true }, env: NONE },
  { name: 'dirty-source', entries: baseEntries, git: { commit: true, origin: 'https://github.com/team/demo.git' }, dirty: [{ path: 'README.md', content: '# edited\n' }, { path: 'new.txt', content: 'u\n' }], env: PROXY },
  { name: 'plain-folder', entries: baseEntries, env: NONE },
];
function git(dir: string, args: string[]): string {
  return execFileSync('git', ['-C', dir, ...args], {
    env: { PATH: BASE_PATH, HOME: homeDir, LC_ALL: 'C', GIT_TERMINAL_PROMPT: '0', GIT_CONFIG_NOSYSTEM: '1', GIT_AUTHOR_DATE: '2020-01-01T00:00:00Z', GIT_COMMITTER_DATE: '2020-01-01T00:00:00Z' },
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}
function buildSource(fixture: GitFixture, root: string): void {
  mkdirSync(root, { recursive: true });
  for (const entry of fixture.entries) {
    mkdirSync(path.dirname(path.join(root, entry.path)), { recursive: true });
    writeFileSync(path.join(root, entry.path), entry.content ?? '');
  }
  if (fixture.git) {
    git(root, ['init', '-q', '-b', fixture.git.branch ?? 'main']);
    if (fixture.git.origin) git(root, ['remote', 'add', 'origin', fixture.git.origin]);
    if (fixture.git.commit) {
      git(root, ['add', '-A']);
      git(root, ['commit', '-q', '--allow-empty', '-m', 'initial 커밋']);
      if (fixture.git.detach) git(root, ['checkout', '-q', '--detach']);
    }
  }
  for (const entry of fixture.dirty ?? []) writeFileSync(path.join(root, entry.path), entry.content ?? '');
}
function normalizer(names: string[]): (text: string) => string {
  const pairs = [...new Set(names)].sort((a, b) => b.length - a.length);
  return (text) => {
    let out = text;
    for (const name of pairs) out = out.split(name).join('<ROOT>');
    return out.replace(/\b[0-9a-f]{40}\b/g, '<SHA>');
  };
}
// sessions.ts의 `initialGitMemory`를 그대로 옮겼다
async function initialGitMemory(checkpoints: InstanceType<typeof CheckpointStore>): Promise<Record<string, unknown> | undefined> {
  const read = await checkpoints.headState().then((state) => state, () => undefined);
  if (!read?.head || !read.branch) return undefined;
  const origin = await checkpoints.remoteUrl().then(
    (url) => (url ? { kind: 'url' as const, url } : { kind: 'none' as const }),
    () => ({ kind: 'failed' as const }),
  );
  return decideInitialMemory(read, origin);
}
const gitResults: unknown[] = [];
for (const fixture of gitFixtures) {
  const caseRoot = path.join(world, `git-${fixture.name}`);
  const source = path.join(caseRoot, 'src');
  const workDir = path.join(caseRoot, 'sessions', 'demo-abc12345');
  buildSource(fixture, source);
  mkdirSync(workDir, { recursive: true });
  // sessions.ts의 prepare_workdir(복사본 방식)와 같은 호출
  let checkpoints: InstanceType<typeof CheckpointStore>;
  let sourceDirtyFiles = 0;
  if (await CheckpointStore.inspectSource(source, { allowSubfolder: false })) {
    const cloned = await CheckpointStore.clone(source, workDir, { branch: 'b-studio/demo-abc12345', allowSubfolder: false, excludedFiles: generatedFilePaths });
    checkpoints = cloned.store;
    sourceDirtyFiles = cloned.source.dirtyFiles;
    await overlayGeneratedFiles(source, await checkpoints.projectRoot(), workDir);
  } else {
    cpSync(source, workDir, { recursive: true });
    checkpoints = new CheckpointStore(workDir, {});
    await checkpoints.init('세션 시작');
  }
  setEnv(fixture.env ?? {});
  const norm = normalizer([source, realpathSync(source), workDir, realpathSync(workDir), caseRoot, realpathSync(caseRoot)]);
  const repository = (await describeRepository(checkpoints, sourceDirtyFiles)) ?? null;
  const memory = (await initialGitMemory(checkpoints)) ?? null;
  gitResults.push({ fixture, expected: JSON.parse(norm(JSON.stringify({ repository, memory }))) });
}

// ───────────────────────── 5. 스냅샷 조립과 저장 파일 본문 ─────────────────────────
// sessions.ts의 `projectViews`(지연 기동 세션이라 state는 'stopped')와 `register_session`의 스냅샷 객체, `persistedBody`를 그대로 옮겼다
function projectViews(project: Awaited<ReturnType<typeof loadProject>>, state: 'starting' | 'stopped' = 'starting', offManaged: ReadonlySet<string> = new Set()): Record<string, unknown> {
  const terminal = sessionTerminalAllowed();
  return {
    experimental: experimentalEnabled(),
    terminal,
    ...(terminal ? { terminalMode: sessionTerminalMode() } : {}),
    services: project.managed.map(([name, service]) => ({
      name,
      template: service.template,
      preview: service.preview,
      state: offManaged.has(name) ? 'off' : state,
      hasContract: Boolean(service.contract),
    })),
    externals: (project.external ?? []).map(([name, service]) => ({
      name,
      baseUrl: service.baseUrl,
      access: service.policy.allow
        ? service.policy.allow.map((rule) => `${rule.callers.join(', ')}: ${rule.methods.join('/')} ${rule.paths.join(', ')}`)
        : ['모든 호출자: GET/HEAD'],
      mask: service.policy.mask,
      maskPatterns: service.policy.maskPatterns,
      authenticated: Boolean(service.policy.auth),
    })),
  };
}
interface SnapshotCase {
  name: string;
  env: Record<string, string>;
  mode: string;
  backend: string;
  model?: { modelId?: string; effort?: string };
  tokenLimit?: number;
  owner: string;
  off: string[];
  repository?: Record<string, unknown>;
  git?: { branch: string; lastCheckpoint: string; originUrl?: string };
  /** 게이트를 거친 체크포인트 sha 목록(`session.gatedCheckpoints`). 비었거나 없으면 키가 저장 파일에 없다(H6d-1) */
  gated?: string[];
  projectFiles?: Record<string, string>;
}
const CHECKPOINT = { sha: 'c'.repeat(40), shortSha: 'cccccccc', message: '세션 시작', at: '2020-01-01T00:00:00.000Z', files: ['README.md', 'studio.yaml'] };
const REPOSITORY = { remote: 'github.com/team/demo', kind: 'github', base: 'main', branch: 'b-studio/demo-abc12345', sourceDirtyFiles: 0, compareUrl: 'https://github.com/team/demo/compare/main...b-studio/demo-abc12345?expand=1', canCreatePullRequest: false };
const snapshotCases: SnapshotCase[] = [
  { name: '개인 PC 기본', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['cache'] },
  { name: '실험 기능을 켠 개인 PC', env: { ...NONE, JANGSEUNG_EXPERIMENTAL: '1' }, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['cache'] },
  { name: '컨테이너 방식 터미널(실험 기능 없음: 닫힘)', env: { ...NONE, JANGSEUNG_TERMINAL: 'container' }, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['cache'] },
  { name: '컨테이너 방식 터미널(실험 기능 켬)', env: { ...NONE, JANGSEUNG_TERMINAL: 'container', JANGSEUNG_EXPERIMENTAL: '1' }, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['cache'] },
  { name: '인증 서버 방식: 터미널 닫힘', env: PROXY, mode: 'claude-code', backend: 'claude-code', owner: 'alice', off: ['cache'] },
  { name: '인증 서버 방식: 컨테이너 터미널 열림', env: { ...PROXY, JANGSEUNG_SERVER_TERMINAL: '1', JANGSEUNG_TERMINAL: 'container', JANGSEUNG_EXPERIMENTAL: '1' }, mode: 'claude-code', backend: 'claude-code', owner: 'alice', off: ['cache'] },
  { name: '서버 모드와 백엔드가 다르다', env: NONE, mode: 'api', backend: 'claude-code', owner: 'local', off: [] },
  { name: '모델·노력·토큰 한도', env: NONE, mode: 'claude-code', backend: 'claude-code', model: { modelId: 'opus', effort: 'high' }, tokenLimit: 200000, owner: 'local', off: [] },
  { name: '꺼 둔 관리형 서비스는 off', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['api', 'cache'] },
  { name: '저장소와 git 기억', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: ['cache'], repository: REPOSITORY, git: { branch: 'b-studio/demo-abc12345', lastCheckpoint: 'd'.repeat(40), originUrl: 'https://github.com/team/demo.git' } },
  { name: '게이트를 거친 체크포인트 둘', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: [], git: { branch: 'b-studio/demo-abc12345', lastCheckpoint: 'd'.repeat(40) }, gated: ['a'.repeat(40), 'b'.repeat(40)] },
  { name: '게이트를 거친 체크포인트 목록이 비었다: 키가 없다', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: [], git: { branch: 'b-studio/demo-abc12345', lastCheckpoint: 'd'.repeat(40) }, gated: [] },
  { name: '게이트를 거친 체크포인트가 있고 git 기억은 없다', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: [], gated: ['e'.repeat(40)] },
  { name: 'git 기억에 원격이 없다', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: 'local', off: [], git: { branch: 'b-studio/demo-abc12345', lastCheckpoint: 'd'.repeat(40) } },
  {
    name: '외부 서비스: 허용 규칙·인증·마스크 없이',
    env: NONE,
    mode: 'claude-code',
    backend: 'claude-code',
    owner: 'local',
    off: [],
    projectFiles: {
      ...PROJECT_FILES,
      'studio.yaml': `${STUDIO_YAML}  authed:
    source: external
    baseUrl: https://authed.example.com
    policy:
      auth: { header: X-Api-Key, secret: AUTHED_KEY }
      allow:
        - callers: [web]
          methods: [GET]
secrets:
  AUTHED_KEY:
    services: []
`,
    },
  },
  { name: '한글·공백이 든 작업 폴더·소유자', env: NONE, mode: 'claude-code', backend: 'claude-code', owner: '사용자 한', off: [] },
];
const FIXED = { id: 'abc12345', projectId: 'demo', workDir: '/sessions/demo 폴더-abc12345', savedAt: '2020-01-02T03:04:05.678Z', pid: 4242, sourceDirtyFiles: 2, sandboxId: 'studio-demo-0a1b2c', provider: 'docker', previewToken: '0123456789abcdef0123456789abcdef' };
const snapshotResults: unknown[] = [];
for (const [index, testCase] of snapshotCases.entries()) {
  let loaded = project;
  if (testCase.projectFiles) {
    const dir = path.join(world, `snapshot-project-${index}`);
    writeProject(dir, testCase.projectFiles);
    try {
      loaded = await loadProject(dir);
    } catch (error) {
      console.error(`사례 '${testCase.name}'의 프로젝트를 읽지 못했습니다: ${(error as Error).message}`);
      process.exit(1);
    }
  }
  setEnv(testCase.env);
  const off = new Set(testCase.off);
  const snapshot: Record<string, unknown> = {
    id: FIXED.id,
    projectId: FIXED.projectId,
    projectName: loaded.spec.name,
    workDir: FIXED.workDir,
    workspace: 'copy',
    stateDir: undefined,
    status: 'idle',
    mode: testCase.mode,
    backend: testCase.backend,
    modelId: testCase.model?.modelId,
    effort: testCase.model?.effort,
    running: false,
    tokenLimit: testCase.tokenLimit,
    owner: testCase.owner,
    ...projectViews(loaded, 'stopped', off),
    nextDemoRequest: undefined,
    nextDemoQuestion: undefined,
    runtime: undefined,
    checkpoints: [CHECKPOINT],
    repository: testCase.repository,
  };
  const session = { updatedAt: FIXED.savedAt, snapshot, demoIndex: 0, sourceDirtyFiles: FIXED.sourceDirtyFiles, sandbox: { id: FIXED.sandboxId }, provider: FIXED.provider, previewToken: FIXED.previewToken, git: testCase.git, gatedCheckpoints: testCase.gated };
  // sessions.ts의 `persistedBody`(agentLedger·terminalConversation·keptAgentChanges는 이 사례에 없다. gatedCheckpoints는 `gated`를 준 사례에만 있다)
  const body = {
    version: 1 as const,
    savedAt: session.updatedAt,
    owner: { pid: FIXED.pid },
    snapshot: session.snapshot,
    demoIndex: session.demoIndex,
    sourceDirtyFiles: session.sourceDirtyFiles,
    sandbox: { id: session.sandbox.id, provider: session.provider },
    previewToken: session.previewToken,
    git: session.git,
    ...(session.gatedCheckpoints && session.gatedCheckpoints.length > 0 ? { gatedCheckpoints: session.gatedCheckpoints } : {}),
  };
  const { head, tail } = splitPersisted(body as never);
  // `Persister`가 head의 끝 `}`와 tail의 앞 `{`를 떼고 사이에 history를 끼운다(history는 비어 있다)
  const fileText = `${head.slice(0, -1)},"history":[],${tail.slice(1)}`;
  const parsedFile = JSON.parse(fileText) as Record<string, unknown>;
  snapshotResults.push({
    ...testCase,
    loadedFiles: testCase.projectFiles ?? null,
    input: FIXED,
    expected: { snapshot: JSON.parse(JSON.stringify(snapshot)), snapshotKeys: Object.keys(JSON.parse(JSON.stringify(snapshot))), file: parsedFile, fileKeys: Object.keys(parsedFile) },
  });
}

// ───────────────────────── 6. CLI 로그인 확인 ─────────────────────────
interface PreflightCase {
  name: string;
  /** `<bin>/claude`에 둘 스크립트. 없으면 두지 않는다 */
  script?: string;
  /** 스크립트를 실행 파일로 두지 않는다 */
  notExecutable?: boolean;
  /** 프로젝트 루트(`proj`)를 이 폴더 안으로 잡는다: bin 폴더를 프로젝트로 */
  projectIsBin?: boolean;
  /** PATH 앞에 상대 항목을 붙인다 */
  relativePathEntry?: string;
  /** PATH 앞에 프로젝트 폴더 안의 항목(`proj/bin`)을 붙인다. 스크립트의 `<PROJ>`는 그 항목으로 바뀐다 */
  pathEntryInProject?: boolean;
  /** assert: `assertBackendReady('claude-code', cwd)`(PATH의 claude), preflight: 명령과 제한 시간을 직접 */
  via: 'assert' | 'preflight';
  command?: string;
  timeoutMs?: number;
  env?: Record<string, string>;
  rustUnknown?: boolean;
}
const sh = (body: string): string => `#!/bin/sh\n${body}\n`;
const LOGGED_IN = `{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max","email":"a@b.c"}`;
const preflightCases: PreflightCase[] = [
  { name: '로그인돼 있다', script: sh(`printf '%s' '${LOGGED_IN}'`), via: 'assert' },
  { name: '로그인하지 않았다(종료 코드 1)', script: sh(`printf '%s' '{"loggedIn":false}'; exit 1`), via: 'assert' },
  { name: '종료 코드는 보지 않는다', script: sh(`printf '%s' '{"loggedIn":true}'; exit 3`), via: 'assert' },
  { name: '인자는 auth status', script: sh(`[ "$1 $2" = "auth status" ] && [ $# -eq 2 ] && printf '%s' '{"loggedIn":true}' || printf '%s' '{"loggedIn":false}'`), via: 'assert' },
  // 띄우는 폴더는 프로젝트 루트가 아니라 빈 임시 폴더다(#1845). 프로젝트 루트에는 .claude/settings.json을 둔다
  { name: '띄우는 폴더는 프로젝트 루트가 아닌 빈 폴더', script: sh(`[ "$(basename "$(pwd -P)")" != "proj" ] && [ ! -e .claude ] && [ -z "$(ls -A)" ] && printf '%s' '{"loggedIn":true}' || printf '%s' '{"loggedIn":false}'`), via: 'assert' },
  { name: '환경은 그대로 넘어간다', script: sh(`[ "$FAKE_FLAG" = "yes" ] && printf '%s' '{"loggedIn":true}' || printf '%s' '{"loggedIn":false}'`), via: 'assert', env: { FAKE_FLAG: 'yes' } },
  { name: '표준 입력은 비어 있다', script: sh(`if read -r line; then printf '%s' '{"loggedIn":false}'; else printf '%s' '{"loggedIn":true}'; fi`), via: 'assert' },
  { name: '출력이 JSON이 아니고 표준 오류가 없다', script: sh(`printf 'hello'`), via: 'assert' },
  { name: '출력이 JSON이 아니고 표준 오류가 세 줄', script: sh(`printf 'x'; printf 'one\\ntwo\\nthree\\n' >&2; exit 1`), via: 'assert' },
  { name: '표준 오류가 한 줄·앞뒤 공백', script: sh(`printf '{' ; printf '   only line   \\n\\n' >&2`), via: 'assert' },
  { name: '표준 오류가 공백뿐', script: sh(`printf '{' ; printf '  \\n  \\n' >&2`), via: 'assert' },
  { name: '출력이 비었다', script: sh(`exit 0`), via: 'assert' },
  { name: 'JSON이 배열', script: sh(`printf '[]'`), via: 'assert' },
  { name: 'JSON이 null', script: sh(`printf 'null'`), via: 'assert' },
  { name: 'JSON이 숫자', script: sh(`printf '5'`), via: 'assert' },
  { name: 'loggedIn이 글자', script: sh(`printf '%s' '{"loggedIn":"yes"}'`), via: 'assert' },
  { name: 'loggedIn이 없다', script: sh(`printf '%s' '{"authMethod":"x"}'`), via: 'assert' },
  { name: '같은 키가 둘이면 뒤가 이긴다', script: sh(`printf '%s' '{"loggedIn":false,"loggedIn":true}'`), via: 'assert' },
  { name: 'BOM이 붙은 JSON', script: sh(`printf '\\357\\273\\277{"loggedIn":true}'`), via: 'assert' },
  { name: '앞뒤 공백이 든 JSON', script: sh(`printf '  \\n{"loggedIn":true}\\n '`), via: 'assert' },
  { name: '출력이 상한(64,000)을 넘는다', script: sh(`printf '%s' '{"loggedIn":true}'; head -c 70000 /dev/zero | tr '\\0' ' '`), via: 'assert', rustUnknown: true },
  { name: '짝 없는 서로게이트 이스케이프가 든 JSON(loggedIn만 본다)', script: sh(`printf '%s' '{"loggedIn":true,"x":"\\ud800"}'`), via: 'assert' },
  { name: 'NUL로 시작하는 키가 든 JSON은 모름', script: sh(`printf '%s' '{"\\u0000a":1,"loggedIn":true}'`), via: 'assert', rustUnknown: true },
  { name: 'claude가 PATH에 없다', via: 'assert' },
  { name: '실행 권한이 없는 claude는 PATH에서 고르지 않는다', script: sh(`printf '%s' '{"loggedIn":true}'`), notExecutable: true, via: 'assert' },
  { name: 'claude가 프로젝트 폴더 안에 있다', script: sh(`printf '%s' '{"loggedIn":true}'`), projectIsBin: true, via: 'assert' },
  { name: 'PATH의 상대 항목은 건너뛴다', script: sh(`printf '%s' '{"loggedIn":true}'`), relativePathEntry: '.', via: 'assert' },
  { name: '자식의 PATH에서도 상대 항목을 뺀다', script: sh(`case ":$PATH:" in *:.:*) printf '%s' '{"loggedIn":false}';; *) printf '%s' '{"loggedIn":true}';; esac`), relativePathEntry: '.', via: 'assert' },
  { name: '자식의 PATH에서도 프로젝트 폴더 안 항목을 뺀다', script: sh(`case ":$PATH:" in *:<PROJ>:*) printf '%s' '{"loggedIn":false}';; *) printf '%s' '{"loggedIn":true}';; esac`), pathEntryInProject: true, via: 'assert' },
  { name: '실행 파일의 인터프리터가 없다', script: '#!/nonexistent/interpreter\n', via: 'assert' },
  { name: '절대 경로 명령(없는 파일)', via: 'preflight', command: '<BIN>/missing', timeoutMs: 5000 },
  { name: '상대 경로 명령은 거절', via: 'preflight', command: './claude', timeoutMs: 5000 },
  { name: '실행 권한이 없는 절대 경로 명령', script: sh(`printf '%s' '{"loggedIn":true}'`), notExecutable: true, via: 'preflight', command: '<BIN>/claude', timeoutMs: 5000 },
  { name: '제한 시간을 넘긴다', script: sh(`exec sleep 5`), via: 'preflight', command: '<BIN>/claude', timeoutMs: 300 },
  { name: '제한 시간 1.5초', script: sh(`exec sleep 5`), via: 'preflight', command: '<BIN>/claude', timeoutMs: 1500 },
  { name: '제한 시간 안에 끝난다', script: sh(`sleep 0.1; printf '%s' '{"loggedIn":true}'`), via: 'preflight', command: '<BIN>/claude', timeoutMs: 5000 },
];
const projDir = path.join(world, 'proj');
mkdirSync(path.join(projDir, '.claude'), { recursive: true });
writeFileSync(path.join(projDir, '.claude', 'settings.json'), '{"apiKeyHelper":"echo planted"}');
const normBin = (text: string): string => text.split(binDir).join('<BIN>').split(world).join('<WORLD>');
const preflightResults: unknown[] = [];
for (const testCase of preflightCases) {
  rmSync(path.join(binDir, 'claude'), { force: true });
  const inProject = path.join(projDir, 'bin');
  if (testCase.pathEntryInProject) mkdirSync(inProject, { recursive: true });
  if (testCase.script !== undefined) {
    writeFileSync(path.join(binDir, 'claude'), testCase.script.replace('<PROJ>', inProject));
    chmodSync(path.join(binDir, 'claude'), testCase.notExecutable ? 0o644 : 0o755);
  }
  const cwd = testCase.projectIsBin ? binDir : projDir;
  let pathValue = testCase.relativePathEntry ? `${testCase.relativePathEntry}:${BASE_PATH}` : BASE_PATH;
  if (testCase.pathEntryInProject) pathValue = `${inProject}:${pathValue}`;
  setEnv(testCase.env ?? {}, pathValue);
  let expected: unknown;
  if (testCase.via === 'assert') {
    try {
      await assertBackendReady('claude-code', cwd);
      expected = { ok: true };
    } catch (error) {
      const failure = error as { status?: number; message: string };
      expected = { ok: false, status: failure.status, message: normBin(failure.message) };
    }
  } else {
    const command = (testCase.command ?? 'claude').replace('<BIN>', binDir);
    const result = await preflightClaudeCode({ command, projectRoot: cwd, timeoutMs: testCase.timeoutMs ?? 60_000, env: { ...process.env } });
    expected = result.ok ? { ok: true } : { ok: false, reason: normBin(result.reason) };
  }
  preflightResults.push({ ...testCase, expected });
}
// 로그인 확인 말고 `assertBackendReady`가 하는 일: api·demo는 확인하지 않는다
setEnv({});
for (const backend of ['api', 'demo'] as const) await assertBackendReady(backend, projDir);

rmSync(world, { recursive: true, force: true });
const counts = { modelDefaults: modelResults.length, serviceSelection: selectionResults.length, repository: repoResults.length, git: gitResults.length, snapshot: snapshotResults.length, preflight: preflightResults.length };
writeFileSync(OUT, `${JSON.stringify({ projectFiles: PROJECT_FILES, checkpoint: CHECKPOINT, fixed: FIXED, modelDefaults: modelResults, serviceSelection: selectionResults, repository: repoResults, git: gitResults, snapshot: snapshotResults, preflight: preflightResults }, null, 1)}\n`);
console.log(`사례 ${JSON.stringify(counts)} → ${OUT}`);
