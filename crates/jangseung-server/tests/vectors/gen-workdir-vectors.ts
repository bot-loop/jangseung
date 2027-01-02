/**
 * 작업 복사본 준비 벡터 생성기(ADR-259, #1530). 기대값은 진짜 TS(`CheckpointStore.inspectSource`·`clone`·`init`, `overlayGeneratedFiles`, `copyProject`)가 만든다. 손으로 쓰지 않는다.
 *
 * 사례마다 임시 폴더에 프로젝트(원본)를 만들고, `sessions.ts`의 `startSession`이 `prepare_workdir`에서 하는 일을 그대로 돌린 뒤
 * 결과 폴더의 **디스크 모양**(파일 목록·종류·권한 비트·내용 해시·링크 대상, `git status`·`git log`·추적 파일·저장소 설정·무시 목록·생성 파일 스냅샷, 첫 체크포인트)을 적는다.
 * Rust(tests/engine_workdir.rs)가 같은 사례를 같은 꼴로 만들어 `prepare_workdir`가 같은 모양을 내는지 견준다.
 *
 * `prepare_workdir`는 `sessions.ts`의 `startSession` 안의 콜백이라 불러 쓸 수 없다. 그 줄들을 아래 `nodePrepare`에 그대로 옮겼다. 옮긴 줄이 `sessions.ts`와 갈라지지 않게
 * 시작할 때 핵심 줄이 `sessions.ts`에 글자 그대로 있는지 확인하고 아니면 멈춘다(`DRIFT_GUARD`).
 *
 * 다르게 달라질 수밖에 없는 것은 바꿔 적는다: 임시 경로(`<SRC>`·`<HOME>`·`<ROOT>`), 40자리 sha(`<SHA>`), 시각은 적지 않는다.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-workdir-vectors.ts
 * 임시 폴더만 쓴다. HOME·git 전역 설정은 임시 폴더로 바꾼다(사용자의 `~/.gitconfig`를 읽지 않는다). 원격 없음, 진짜 docker·모델·GitHub를 쓰지 않는다.
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { CheckpointStore } from '../../../../packages/agent/src/index';
import { copyProject } from '../../../../apps/studio/lib/server/copy-project';
import { generatedFilePaths, overlayGeneratedFiles } from '../../../../apps/studio/lib/server/project-registry';

const OUT = process.env.VECTOR_OUT ?? path.join(import.meta.dirname, 'workdir-vectors.json');
const PROJECT_ID = 'demo';
const SESSION_ID = 'abc12345';

// ── 임시 세계 ────────────────────────────────────────────────────────
const world = mkdtempSync(path.join(tmpdir(), 'wdvec-'));
const homeDir = path.join(world, 'home');
mkdirSync(homeDir, { recursive: true });
process.env.HOME = homeDir;
for (const key of Object.keys(process.env)) if (key.startsWith('GIT_')) delete process.env[key];
writeFileSync(path.join(homeDir, '.gitconfig'), '[user]\n\tname = Fixture User\n\temail = fixture@example.invalid\n[init]\n\tdefaultBranch = main\n');

// ── 드리프트 보호: 옮긴 줄이 sessions.ts에 있는가 ─────────────────────
const sessionsSource = readFileSync(path.join(import.meta.dirname, '../../../../apps/studio/lib/server/sessions.ts'), 'utf8');
const DRIFT_GUARD = [
  "await copyProject(source.root, workDir);",
  "checkpoints = new CheckpointStore(workDir, { author });",
  "firstCheckpoint = await checkpoints.init('세션 시작');",
  "firstCheckpoint = await checkpoints.init('세션 시작 (내 폴더)');",
  "checkpoints = new CheckpointStore(workDir, { author, gitDir: path.join(stateDir, '.git'), pinWorkTree: { real: pinnedReal } });",
  "} else if (await CheckpointStore.inspectSource(source.root, { allowSubfolder })) {",
  "const allowSubfolder = source.spec.repository?.monorepo === true;",
  "await overlayGeneratedFiles(source.root, await checkpoints.projectRoot(), workDir);",
  "await checkpoints.refreshExcludedSnapshot(firstCheckpoint.sha);",
  "return `b-studio/${projectId}-${sessionId}`;",
];
for (const line of DRIFT_GUARD) {
  if (!sessionsSource.includes(line)) {
    console.error(`sessions.ts에서 옮긴 줄을 찾지 못해 멈춥니다(생성기를 sessions.ts에 맞춰 고치세요): ${line}`);
    process.exit(1);
  }
}

// ── 사례 ────────────────────────────────────────────────────────────
interface Entry {
  path: string;
  kind?: 'file' | 'dir' | 'link' | 'exec';
  content?: string;
  mode?: string;
  target?: string;
  /** 첫 커밋 뒤에 만든다(추적하지 않는 파일·고친 파일) */
  late?: boolean;
}
interface Fixture {
  name: string;
  workspace: 'copy' | 'local';
  allowSubfolder?: boolean;
  /** 원본 폴더를 두는 상위 폴더 이름(`build`로 두면 원본 경로에 `/build/`가 든다) */
  prefix?: string;
  /** 프로젝트 폴더(원본 루트에서의 상대 경로). 기본은 원본 루트 */
  projectDir?: string;
  entries: Entry[];
  git?: { at?: string; commit: boolean; branch?: string; origin?: string; detach?: boolean };
}

const bigText = 'line\n'.repeat(50);
const base: Entry[] = [
  { path: 'README.md', content: '# demo\n' },
  { path: 'src', kind: 'dir' },
  { path: 'src/main.ts', content: 'export const a = 1;\n' },
  { path: 'src/공백 있는 파일.txt', content: '한글 이름과 공백\n' },
  { path: 'run.sh', kind: 'exec', content: '#!/bin/sh\necho hi\n' },
  { path: 'secret.sh', kind: 'file', content: 'x\n', mode: '700' },
  { path: '.hidden', content: 'hidden\n' },
  { path: '.config/app.json', content: '{}\n' },
  { path: 'empty', kind: 'dir' },
  { path: 'deep/a/b/c/d.txt', content: bigText },
  { path: 'link-rel', kind: 'link', target: 'README.md' },
  { path: 'link-abs', kind: 'link', target: '/etc/hosts' },
  { path: 'link-dangling', kind: 'link', target: 'nope' },
  { path: 'link-dir', kind: 'link', target: 'src' },
  { path: 'src/link-up', kind: 'link', target: '../README.md' },
];
const noisy: Entry[] = [
  { path: 'node_modules/pkg/index.js', content: 'm\n' },
  { path: 'build/out.txt', content: 'o\n' },
  { path: 'pkg/build/x.txt', content: 'x\n' },
  { path: '.next/cache', content: 'c\n' },
  { path: '.venv/pyvenv.cfg', content: 'v\n' },
  { path: '.gradle/g', content: 'g\n' },
  { path: 'builds/keep.txt', content: 'k\n' },
  { path: 'node_modules_keep/x', content: 'k\n' },
];
const generated: Entry[] = [
  { path: 'studio.yaml', content: 'name: demo\n', late: true },
  { path: 'compose.b-studio.yaml', content: 'services: {}\n', late: true },
  { path: 'zeta/Dockerfile.b-studio', content: 'FROM busybox:1.37\n', late: true },
  { path: 'alpha/Dockerfile.b-studio', content: 'FROM busybox:1.37\n', late: true },
  { path: 'apps/web/Dockerfile.b-studio', content: 'FROM busybox:1.37\n', late: true },
  { path: '.git/info/exclude', content: '# local\n/studio.yaml\n', late: true },
];

const fixtures: Fixture[] = [
  { name: 'plain-folder', workspace: 'copy', entries: [...base, ...noisy, { path: 'private/x.txt', content: 'p\n' }, { path: 'private', kind: 'dir', mode: '700' }, { path: 'odd/y.txt', content: 'y\n' }, { path: 'odd', kind: 'dir', mode: '705' }] },
  { name: 'empty-folder', workspace: 'copy', entries: [] },
  { name: 'only-empty-dir', workspace: 'copy', entries: [{ path: 'only', kind: 'dir' }] },
  { name: 'path-has-build-segment', workspace: 'copy', prefix: 'build', entries: [...base] },
  { name: 'git-committed', workspace: 'copy', entries: [...base, { path: '.gitignore', content: 'ignored.txt\ndist/\n' }, ...noisy.filter((entry) => entry.path.startsWith('builds')), { path: 'ignored.txt', content: 'i\n', late: true }, { path: 'dist/o.js', content: 'o\n', late: true }], git: { commit: true } },
  {
    name: 'git-dirty-late',
    workspace: 'copy',
    entries: [...base, { path: 'README.md', content: '# edited\n', late: true }, { path: 'untracked.txt', content: 'u\n', late: true }, { path: 'src/new 파일.ts', content: 'n\n', late: true }],
    git: { commit: true, branch: 'trunk' },
  },
  { name: 'git-with-origin', workspace: 'copy', entries: [...base], git: { commit: true, origin: 'https://example.invalid/team/demo.git' } },
  { name: 'git-unborn', workspace: 'copy', entries: [...base], git: { commit: false } },
  { name: 'git-detached', workspace: 'copy', entries: [...base], git: { commit: true, detach: true } },
  { name: 'git-generated-overlay', workspace: 'copy', entries: [...base, ...generated], git: { commit: true } },
  { name: 'git-generated-overlay-not-ignored', workspace: 'copy', entries: [...base, ...generated.filter((entry) => !entry.path.startsWith('.git/'))], git: { commit: true } },
  {
    name: 'monorepo-subfolder-allowed',
    workspace: 'copy',
    allowSubfolder: true,
    projectDir: 'apps/web',
    entries: [{ path: 'apps/web/index.ts', content: 'w\n' }, { path: 'apps/api/main.ts', content: 'a\n' }, { path: 'shared/lib.ts', content: 'l\n' }, { path: 'apps/web/studio.yaml', content: 'name: web\n', late: true }, { path: 'apps/web/Dockerfile.b-studio', content: 'FROM busybox:1.37\n', late: true }, { path: '.git/info/exclude', content: '/apps/web/studio.yaml\nDockerfile.b-studio\n', late: true }],
    git: { at: '.', commit: true },
  },
  { name: 'monorepo-subfolder-not-allowed', workspace: 'copy', allowSubfolder: false, projectDir: 'apps/web', entries: [{ path: 'apps/web/index.ts', content: 'w\n' }, { path: 'apps/api/main.ts', content: 'a\n' }], git: { at: '.', commit: true } },
  { name: 'local-plain', workspace: 'local', entries: [...base, ...noisy] },
  { name: 'local-empty', workspace: 'local', entries: [] },
  { name: 'local-git-committed', workspace: 'local', entries: [...base, { path: 'README.md', content: '# edited\n', late: true }, { path: 'u.txt', content: 'u\n', late: true }], git: { commit: true } },
  { name: 'local-git-unborn', workspace: 'local', entries: [...base], git: { commit: false } },
  { name: 'local-nested-repo', workspace: 'local', entries: [...base, { path: 'inner/a.txt', content: 'a\n' }, { path: 'inner/.git/HEAD', content: 'ref: refs/heads/main\n' }] },
];

// ── 원본 만들기 ─────────────────────────────────────────────────────
function git(dir: string, args: string[], extra: Record<string, string> = {}): string {
  return execFileSync('git', ['-C', dir, ...args], {
    env: { PATH: process.env.PATH ?? '', HOME: homeDir, LC_ALL: 'C', GIT_TERMINAL_PROMPT: '0', GIT_CONFIG_NOSYSTEM: '1', GIT_AUTHOR_DATE: '2020-01-01T00:00:00Z', GIT_COMMITTER_DATE: '2020-01-01T00:00:00Z', ...extra },
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

function writeEntry(root: string, entry: Entry): void {
  const target = path.join(root, entry.path);
  mkdirSync(path.dirname(target), { recursive: true });
  const kind = entry.kind ?? 'file';
  if (kind === 'dir') {
    mkdirSync(target, { recursive: true });
  } else if (kind === 'link') {
    symlinkSync(entry.target ?? '', target);
  } else {
    writeFileSync(target, entry.content ?? '');
    chmodSync(target, kind === 'exec' ? 0o755 : parseInt(entry.mode ?? '644', 8));
  }
  if (kind === 'dir' && entry.mode) chmodSync(target, parseInt(entry.mode, 8));
}

function buildSource(fixture: Fixture, parent: string): { root: string; project: string } {
  const root = path.join(parent, ...(fixture.prefix ? [fixture.prefix] : []), fixture.name);
  mkdirSync(root, { recursive: true });
  for (const entry of fixture.entries.filter((e) => !e.late)) writeEntry(root, entry);
  if (fixture.git) {
    const at = path.join(root, fixture.git.at ?? '.');
    git(at, ['init', '-q', '-b', fixture.git.branch ?? 'main']);
    if (fixture.git.origin) git(at, ['remote', 'add', 'origin', fixture.git.origin]);
    if (fixture.git.commit) {
      git(at, ['add', '-A']);
      git(at, ['commit', '-q', '--allow-empty', '-m', 'initial 커밋']);
      if (fixture.git.detach) git(at, ['checkout', '-q', '--detach']);
    }
  }
  for (const entry of fixture.entries.filter((e) => e.late)) writeEntry(root, entry);
  return { root, project: path.join(root, fixture.projectDir ?? '.') };
}

// ── Node가 하는 일(sessions.ts의 prepare_workdir) ───────────────────
async function nodePrepare(fixture: Fixture, source: string, sessionsRoot: string): Promise<{ workDir: string; stateDir?: string; first: { message: string; files: string[] }; dirty: number; kind: string }> {
  const sessionDir = path.join(sessionsRoot, `${PROJECT_ID}-${SESSION_ID}`);
  // 코어의 make_home: 저장소는 없으면 만들고 세션 폴더는 배타적으로 만든다
  mkdirSync(sessionsRoot, { recursive: true });
  mkdirSync(sessionDir);
  let workDir = sessionDir;
  let stateDir: string | undefined;
  let checkpoints: CheckpointStore;
  let firstCheckpoint;
  let sourceDirtyFiles = 0;
  let kind = 'copied';
  const workspace = fixture.workspace;
  if (workspace === 'local') {
    workDir = source;
    stateDir = sessionDir;
    checkpoints = new CheckpointStore(workDir, { gitDir: path.join(stateDir, '.git') });
    firstCheckpoint = await checkpoints.init('세션 시작 (내 폴더)');
    kind = 'local';
  } else {
    const allowSubfolder = fixture.allowSubfolder === true;
    if (await CheckpointStore.inspectSource(source, { allowSubfolder })) {
      const cloned = await CheckpointStore.clone(source, workDir, { branch: `b-studio/${PROJECT_ID}-${SESSION_ID}`, allowSubfolder, excludedFiles: generatedFilePaths });
      checkpoints = cloned.store;
      firstCheckpoint = cloned.start;
      sourceDirtyFiles = cloned.source.dirtyFiles;
      await overlayGeneratedFiles(source, await checkpoints.projectRoot(), workDir);
      await checkpoints.refreshExcludedSnapshot(firstCheckpoint.sha);
      kind = 'cloned';
    } else {
      await copyProject(source, workDir);
      checkpoints = new CheckpointStore(workDir, {});
      firstCheckpoint = await checkpoints.init('세션 시작');
    }
  }
  return { workDir, stateDir, first: { message: firstCheckpoint.message, files: [...firstCheckpoint.files] }, dirty: sourceDirtyFiles, kind };
}

// ── 디스크 모양 ─────────────────────────────────────────────────────
function walk(root: string, skip: ReadonlySet<string>, out: string[] = [], rel = ''): string[] {
  const names = readdirSync(path.join(root, rel)).sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
  for (const name of names) {
    const relative = rel ? `${rel}/${name}` : name;
    if (!rel && skip.has(name)) continue;
    const full = path.join(root, relative);
    const info = lstatSync(full);
    const mode = (info.mode & 0o7777).toString(8);
    if (info.isSymbolicLink()) out.push(`link ${relative} -> ${readlinkSync(full)}`);
    else if (info.isDirectory()) {
      out.push(`dir ${mode} ${relative}`);
      walk(root, skip, out, relative);
    } else out.push(`file ${mode} ${relative} ${createHash('sha256').update(readFileSync(full)).digest('hex')}`);
  }
  return out;
}

interface Names {
  src: string[];
  home: string[];
  root: string[];
}
function normalizer(names: Names): (text: string) => string {
  const pairs: Array<[string, string]> = [
    ...names.src.map((p): [string, string] => [p, '<SRC>']),
    ...names.home.map((p): [string, string] => [p, '<HOME>']),
    ...names.root.map((p): [string, string] => [p, '<ROOT>']),
  ].sort((a, b) => b[0].length - a[0].length);
  return (text) => {
    let out = text;
    for (const [from, to] of pairs) out = out.split(from).join(to);
    return out.replace(/\b[0-9a-f]{40}\b/g, '<SHA>');
  };
}

function gitFacts(dir: string, gitDir: string | undefined, norm: (text: string) => string): Record<string, string | string[]> {
  const place = gitDir ? ['--git-dir', gitDir, '--work-tree', dir] : [];
  const run = (args: string[]): string => {
    try {
      return git(dir, [...place, ...args]);
    } catch (error) {
      return `ERR ${(error as Error).message.split('\n')[0]}`;
    }
  };
  const lines = (text: string): string[] => norm(text).split('\n').filter(Boolean);
  const gdir = gitDir ?? path.join(dir, '.git');
  const exclude = (() => {
    try {
      return readFileSync(path.join(gdir, 'info', 'exclude'), 'utf8');
    } catch {
      return 'NONE';
    }
  })();
  const excluded: string[] = [];
  try {
    const base = path.join(gdir, 'b-studio', 'excluded');
    for (const sha of readdirSync(base)) for (const line of walk(path.join(base, sha), new Set())) excluded.push(norm(line));
  } catch {
    // 스냅샷이 없다
  }
  return {
    status: lines(run(['status', '--porcelain=v1', '--untracked-files=all'])),
    log: lines(run(['log', '--format=%s'])),
    count: lines(run(['rev-list', '--count', 'HEAD'])),
    branch: lines(run(['branch', '--show-current'])),
    tracked: lines(run(['ls-files', '-s'])),
    // 파일 시스템에 달린 두 값은 뺀다(리눅스에는 없다. 트러블슈팅 378)
    config: lines(run(['config', '--local', '--list']))
      .filter((line) => !line.startsWith('core.ignorecase=') && !line.startsWith('core.precomposeunicode='))
      .sort(),
    exclude: norm(exclude).split('\n'),
    excluded,
    gitTop: readdirSync(gdir).filter((name) => ['b-studio-hooks', 'info', 'hooks', 'refs', 'HEAD', 'config', 'index'].includes(name)).sort(),
  };
}

function shapeOf(fixture: Fixture, result: Awaited<ReturnType<typeof nodePrepare>>, source: string, names: Names): Record<string, unknown> {
  const norm = normalizer(names);
  const shape: Record<string, unknown> = { kind: result.kind, firstMessage: result.first.message, firstFiles: [...result.first.files].sort(), dirty: result.dirty };
  if (fixture.workspace === 'local') {
    shape.user = walk(source, new Set(['.git'])).map(norm);
    shape.userGit = lstatExists(path.join(source, '.git'));
    shape.state = walk(result.stateDir!, new Set(['.git'])).map(norm);
    shape.facts = gitFacts(source, path.join(result.stateDir!, '.git'), norm);
  } else {
    shape.tree = walk(result.workDir, new Set(['.git'])).map(norm);
    shape.facts = gitFacts(result.workDir, undefined, norm);
  }
  return shape;
}

function lstatExists(file: string): boolean {
  try {
    lstatSync(file);
    return true;
  } catch {
    return false;
  }
}

// ── 돌리기 ──────────────────────────────────────────────────────────
const cases: Array<{ fixture: Fixture; expected: { ok: true; shape: Record<string, unknown> } | { ok: false; message: string } }> = [];
for (const fixture of fixtures) {
  const caseRoot = mkdtempSync(path.join(world, 'case-'));
  const sourceParent = path.join(caseRoot, 'srcs');
  const sessionsRoot = path.join(caseRoot, 'sessions');
  const { root, project } = buildSource(fixture, sourceParent);
  const home = path.join(sessionsRoot, `${PROJECT_ID}-${SESSION_ID}`);
  const names: Names = { src: [...new Set([realpathSync(root), root, realpathSync(project), project])], home: [home], root: [sessionsRoot, caseRoot] };
  // 세션 폴더가 만들어진 뒤의 실제 경로도 센다
  const norm0 = (): Names => ({ ...names, home: [...new Set([...names.home, realpathSync(home)])], root: [...new Set([...names.root, realpathSync(sessionsRoot)])] });
  try {
    const result = await nodePrepare(fixture, project, sessionsRoot);
    cases.push({ fixture, expected: { ok: true, shape: shapeOf(fixture, result, project, norm0()) } });
  } catch (error) {
    let finalNames: Names = names;
    try {
      finalNames = norm0();
    } catch {
      // 세션 폴더가 아직 없다
    }
    cases.push({ fixture, expected: { ok: false, message: normalizer(finalNames)((error as Error).message) } });
  }
}
rmSync(world, { recursive: true, force: true });
writeFileSync(OUT, `${JSON.stringify({ projectId: PROJECT_ID, sessionId: SESSION_ID, cases }, null, 1)}\n`);
console.log(`사례 ${cases.length}개(성공 ${cases.filter((c) => c.expected.ok).length}, 실패 ${cases.filter((c) => !c.expected.ok).length}) → ${OUT}`);
