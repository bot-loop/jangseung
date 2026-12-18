/**
 * 지금 변경 벡터 생성기(#1938, ADR-367). 기대값은 진짜 TS(`CheckpointStore.pendingChanges`·`pendingPatch`·`list`와 `sessions.ts`의 `liveChanges`가 하는 일)가 만든다. 손으로 쓰지 않는다.
 *
 * `liveChanges`·`newFilePatch`·`countPatchLines`는 내보내지 않은 함수이고 세션 객체에 묶여 있어 불러 쓸 수 없다. 그 줄들을 아래 `nodeLiveChanges` 등에 그대로 옮겼다.
 * 옮긴 줄이 갈라지지 않게 시작할 때 `sessions.ts`의 해당 함수 글과 상수 줄이 아래 `PINNED`의 해시와 같은지 확인하고 아니면 멈춘다.
 * 시크릿 가림(`session.sandbox.redact`)은 시크릿을 쥐지 않은 세션의 모양인 "원문 그대로"로 넘긴다(Rust는 시크릿이 있거나 선언을 확인하지 못한 세션을 501로 닫는다). 기준 브랜치 비교는 옮기지 않았다(원격 저장소가 있는 세션은 501).
 *
 * 사례마다 임시 폴더에 저장소를 만들고 `steps`를 순서대로 돌린 뒤 지금 변경을 읽어 `JSON.stringify`한 글자(키 순서까지)를 적는다. 같은 `steps`를 Rust(tests/engine_live_changes.rs)가 같은 순서로 돌려
 * 같은 글자를 내는지 견준다. 던진 사례(`ok: false`)는 Rust가 오류를 내야 한다(Node는 500).
 *
 * 기계에 달린 값을 벡터에 넣지 않는다: 체크포인트 짧은 sha(`head`)는 시각·작성자에 달려 `<HEAD>`로 바꿔 적고 Rust가 `git rev-parse --short HEAD`와 같은지 따로 본다.
 * 임시 경로·시각·inode가 없고, `core.ignorecase`·`core.precomposeunicode`는 사례마다 명시한다. 대소문자만 다른 이름은 쓰지 않는다. 큰 내용은 `fill` 단계가 만든다(같은 규칙을 Rust가 쓴다).
 *
 * 목록 순서는 Node가 `localeCompare`, Rust가 UTF-16 코드 단위 순서라(ADR-289 ④) 생성기가 코드 단위 순서로 다시 정렬해 적는다.
 *
 * Node와 일부러 다른 것(이 생성기가 견주지 않고 Rust 시험이 따로 고정한다): 위험한 저장소 설정(`dangerous-config`: Node는 설정을 보지 않고 답한다), 파일 이름이 git 패턴 모양일 때의 diff(`GIT_LITERAL_PATHSPECS`),
 * 새 파일을 읽을 때 링크를 따라가지 않는 점.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-live-changes-vectors.ts
 * 임시 폴더만 쓴다. HOME·git 전역 설정은 임시 폴더로 바꾼다. 원격 없음, 진짜 docker·모델·GitHub를 쓰지 않는다. 권한 없는 사용자로 돌려야 한다(읽을 수 없는 파일 사례).
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { lstat, open } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { CheckpointStore } from '../../../../packages/agent/src/index';
import { isDeniedPath } from '../../../../apps/studio/lib/server/file-watch';

const OUT = process.env.VECTOR_OUT ?? path.join(import.meta.dirname, 'live-changes-vectors.json');

if (process.getuid?.() === 0) {
  console.error('권한 없는 사용자로 돌려야 합니다(읽을 수 없는 파일 사례가 root에서는 읽힙니다)');
  process.exit(1);
}

const world = realpathSync(mkdtempSync(path.join(tmpdir(), 'lcvec-')));
const homeDir = path.join(world, 'home');
mkdirSync(homeDir, { recursive: true });
process.env.HOME = homeDir;
process.env.XDG_CONFIG_HOME = path.join(homeDir, '.config');
for (const key of Object.keys(process.env)) if (key.startsWith('GIT_')) delete process.env[key];
writeFileSync(path.join(homeDir, '.gitconfig'), '[user]\n\tname = Fixture User\n\temail = fixture@example.invalid\n[init]\n\tdefaultBranch = main\n');

// ── 드리프트 보호: 옮긴 함수의 글이 바뀌었는가 ───────────────────────
const sessionsSource = readFileSync(path.join(import.meta.dirname, '../../../../apps/studio/lib/server/sessions.ts'), 'utf8');
function functionText(name: string, prefix: string): string {
  const head = `${prefix}function ${name}(`;
  const start = sessionsSource.indexOf(head);
  if (start < 0) throw new Error(`sessions.ts에서 ${name}을 찾지 못했습니다`);
  const end = sessionsSource.indexOf('\n}\n', start);
  return sessionsSource.slice(start, end + 3);
}
function constantsText(): string {
  const start = sessionsSource.indexOf('const LIVE_CHANGES_MAX_FILES');
  const marker = 'const LIVE_NEW_FILE_BYTES = 96 * 1024;';
  const end = sessionsSource.indexOf(marker, start);
  if (start < 0 || end < 0) throw new Error('sessions.ts에서 지금 변경의 상수를 찾지 못했습니다');
  return sessionsSource.slice(start, end + marker.length);
}
const PINNED: Record<string, { text: () => string; sha256: string }> = {
  constants: { text: constantsText, sha256: 'e1809b693148d652e23bfbc2bf8ef2d5bd4b7fb5a2923b1ad81defebfdc5145b' },
  countPatchLines: { text: () => functionText('countPatchLines', ''), sha256: 'f8a84e9bb08592f00f82095d6c37b0b5103bc4b729f034c9ea9e264b2ac562f7' },
  newFilePatch: { text: () => functionText('newFilePatch', 'async '), sha256: '69840177dee062862de493d12e319ee172163ea8392a750d5f15eb129bcc95d7' },
  liveChanges: { text: () => functionText('liveChanges', 'async '), sha256: '06c6de91e5a6b292dec81be2f03ecc3556f37e4fc6880f670f22ccf55752b8fa' },
};
for (const [name, pin] of Object.entries(PINNED)) {
  const actual = createHash('sha256').update(pin.text()).digest('hex');
  if (actual !== pin.sha256) {
    console.error(`sessions.ts의 ${name}이 바뀌었습니다(해시 ${actual}). 생성기의 옮긴 줄과 Rust(jangseung_io::live_changes)를 고친 뒤 PINNED를 갱신하세요`);
    process.exit(1);
  }
}

// ── 옮긴 줄(sessions.ts) ────────────────────────────────────────────
const LIVE_CHANGES_MAX_FILES = 300;
const LIVE_CHANGES_MAX_CHARS = 600_000;
const LIVE_NEW_FILE_BYTES = 96 * 1024;

interface LiveChangeFile {
  file: string;
  change: string;
  patch?: string;
  binary?: boolean;
  unsupported?: boolean;
  truncated?: boolean;
  added: number;
  removed: number;
}

function countPatchLines(patch: string): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of patch.split('\n')) {
    if (line.startsWith('+++') || line.startsWith('---')) continue;
    if (line.startsWith('+')) added++;
    else if (line.startsWith('-')) removed++;
  }
  return { added, removed };
}

async function newFilePatch(root: string, file: string, redact: (text: string) => string): Promise<Pick<LiveChangeFile, 'patch' | 'binary' | 'unsupported' | 'truncated'>> {
  const absolute = path.join(root, file);
  const info = await lstat(absolute).catch(() => undefined);
  if (!info || !info.isFile()) return { unsupported: true };
  const handle = await open(absolute, 'r');
  let buffer: Buffer;
  try {
    const chunk = Buffer.alloc(Math.min(info.size, LIVE_NEW_FILE_BYTES));
    const { bytesRead } = await handle.read(chunk, 0, chunk.length, 0);
    buffer = chunk.subarray(0, bytesRead);
  } finally {
    await handle.close();
  }
  if (buffer.subarray(0, 8_000).includes(0)) return { binary: true };
  const cut = info.size > buffer.length;
  // 자른 끝의 깨진 글자와 반쪽 줄은 버린다
  let text = buffer.toString('utf8');
  if (cut) text = text.slice(0, Math.max(0, text.lastIndexOf('\n') + 1));
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  const body = lines.map((line) => `+${line}`).join('\n');
  const patch = redact(`--- /dev/null\n+++ b/${file}\n@@ -0,0 +1,${lines.length} @@\n${body}${body ? '\n' : ''}`);
  return { patch, ...(cut ? { truncated: true } : {}) };
}

/** `liveChanges(id)`에서 세션에 묶인 부분(세션 찾기·시크릿 새로 읽기·기준 브랜치)을 뺀 몸통. 가림은 원문 그대로다 */
async function nodeLiveChanges(store: CheckpointStore, projectRoot: string): Promise<unknown> {
  const redact = (text: string) => text;
  // Node는 `localeCompare`(기계의 ICU)로 정렬하고 Rust는 UTF-16 코드 단위 순서로 정렬한다(ADR-289 ④). 벡터는 두 쪽이 같은 순서에서 견주도록 코드 단위 순서로 다시 정렬한다
  const pending = (await store.pendingChanges()).filter((change) => !isDeniedPath(change.file)).sort((a, b) => (a.file < b.file ? -1 : a.file > b.file ? 1 : 0));
  const files: LiveChangeFile[] = [];
  let chars = 0;
  let truncated = pending.length > LIVE_CHANGES_MAX_FILES;
  for (const change of pending.slice(0, LIVE_CHANGES_MAX_FILES)) {
    if (chars >= LIVE_CHANGES_MAX_CHARS) {
      truncated = true;
      files.push({ ...change, added: 0, removed: 0, truncated: true });
      continue;
    }
    const shown: Pick<LiveChangeFile, 'patch' | 'binary' | 'unsupported' | 'truncated'> =
      change.change === 'added'
        ? await newFilePatch(projectRoot, change.file, redact).catch(() => ({ unsupported: true as const }))
        : await store.pendingPatch(change.file, redact).then((patch) => (/^Binary files /m.test(patch) ? { binary: true as const } : { patch, ...(patch.includes('[... 길어서') ? { truncated: true as const } : {}) }));
    chars += shown.patch?.length ?? 0;
    files.push({ ...change, ...shown, ...countPatchLines(shown.patch ?? '') });
  }
  const head = (await store.list(2).catch(() => []))[0]?.shortSha;
  return { files, truncated, ...(head ? { head } : {}) };
}

// ── 사례 틀 ─────────────────────────────────────────────────────────
type Step =
  | { op: 'write'; path: string; content?: string; base64?: string; mode?: string }
  /** 내용 = head + unit × times + tail. 큰 파일을 벡터에 그대로 적지 않으려는 단계다 */
  | { op: 'fill'; path: string; head?: string; unit: string; times: number; tail?: string }
  | { op: 'mkdir'; path: string }
  | { op: 'link'; path: string; target: string }
  | { op: 'rm'; path: string }
  | { op: 'rename'; from: string; to: string }
  | { op: 'chmod'; path: string; mode: string }
  | { op: 'git'; args: string[] }
  | { op: 'init' };

interface Fixture {
  name: string;
  /** 모노레포 하위 폴더(저장소 루트 기준). `b-studio.subdir`로 남는다 */
  subdir?: string;
  steps: Step[];
}

const w = (p: string, content = '', mode?: string): Step => ({ op: 'write', path: p, content, ...(mode ? { mode } : {}) });
const b = (p: string, bytes: number[]): Step => ({ op: 'write', path: p, base64: Buffer.from(bytes).toString('base64') });
const fill = (p: string, unit: string, times: number, head = '', tail = ''): Step => ({ op: 'fill', path: p, unit, times, ...(head ? { head } : {}), ...(tail ? { tail } : {}) });
const sh = (...args: string[]): Step => ({ op: 'git', args });

const prelude = (subdir?: string): Step[] => [
  sh('init', '-q', '-b', 'main'),
  sh('config', 'core.ignorecase', 'false'),
  sh('config', 'core.precomposeunicode', 'false'),
  ...(subdir ? [sh('config', 'b-studio.subdir', subdir)] : []),
];

const base: Step[] = [w('README.md', '# demo\n'), w('src/main.ts', 'export const a = 1;\n'), w('src/공백 있는 파일.txt', '한글 이름과 공백\n'), w('keep.txt', 'keep\n'), w('gone.txt', 'gone\n')];

const LINE = `${'x'.repeat(63)}\n`;
const BULK = Array.from({ length: 305 }, (_, i) => w(`bulk/f${String(i).padStart(3, '0')}.txt`, `file ${i}\n`));
const CAPS = Array.from({ length: 6 }, (_, i) => `cap/c${i}.txt`);
const NEWS = Array.from({ length: 9 }, (_, i) => `news/n${i}.txt`);

/**
 * 글자 수 합이 정확히 `total`(상한 600000이면 닿은 것, 하나 모자라면 닿지 않은 것)이 되는 새 파일 여섯과 그 뒤의 일곱째 파일.
 * 새 파일의 패치 길이는 머리(`--- /dev/null\n+++ b/<이름>\n@@ -0,0 +1,<줄수> @@\n`) + 줄마다 (`+`·글자 수·`\n`)이라 파일 크기를 정해 맞춘다. 일곱째 파일은 합이 상한에 닿았으면 내용을 읽지 않는다
 */
function exactCapSteps(total: number): Step[] {
  const head = (name: string, lines: number): number => `--- /dev/null\n+++ b/${name}\n@@ -0,0 +1,${lines} @@\n`.length;
  const steps: Step[] = [];
  let sum = 0;
  // 앞 다섯: 줄 1536개, 줄마다 글자 63개
  for (let i = 0; i < 5; i++) {
    const name = `ex/a${i}.txt`;
    steps.push(fill(name, LINE, 1536));
    sum += head(name, 1536) + 1536 * (63 + 2);
  }
  // 여섯째: 짧은 줄(31글자) 3000개. 첫 줄의 길이로 합을 맞춘다. 파일 크기가 읽는 상한(96KiB)을 넘지 않아야 한다
  const name = 'ex/a5.txt';
  const lines = 3000;
  const short = 'z'.repeat(31);
  const first = total - sum - head(name, lines) - (lines - 1) * (31 + 2) - 2;
  if (first < 1 || (lines - 1) * 32 + first + 1 > LIVE_NEW_FILE_BYTES) throw new Error(`맞출 수 없는 합계 ${total}`);
  steps.push({ op: 'write', path: name, content: `${'y'.repeat(first)}\n${`${short}\n`.repeat(lines - 1)}` });
  steps.push(w('ex/b.txt', 'seventh\n'));
  return steps;
}

const fixtures: Fixture[] = [
  { name: 'clean', steps: [...prelude(), ...base, { op: 'init' }] },
  {
    name: 'mixed',
    steps: [
      ...prelude(),
      ...base,
      w('app/[id]/page.tsx', 'export default 1;\n'),
      b('x.bin', [0, 1, 2, 3]),
      w('crlf.txt', 'a\r\nb\r\n'),
      w('rbin.txt', 'plain\n'),
      w('.env', 'A=1\n'),
      w('node_modules/pkg/index.js', 'm\n'),
      w('exec.sh', '#!/bin/sh\n'),
      { op: 'init' },
      w('README.md', '# edited\n'),
      { op: 'rm', path: 'gone.txt' },
      w('app/[id]/page.tsx', 'export default 2;\n'),
      b('x.bin', [0, 9, 9, 9]),
      w('crlf.txt', 'a\r\nc\r\n'),
      w('rbin.txt', 'x\rBinary files y z\n'),
      w('.env', 'A=2\n'),
      w('node_modules/pkg/index.js', 'm2\n'),
      { op: 'chmod', path: 'exec.sh', mode: '755' },
      w('src/new.ts', 'n\n'),
      w('src/새 파일 (1).ts', '한글\n'),
      b('bin-new.dat', [65, 0, 66]),
      w('empty.txt', ''),
      w('crlf-new.txt', 'x\r\ny\r\n'),
      w('no-newline.txt', 'last line without newline'),
      w('bom.txt', '﻿bom first\n'),
      w('marks.txt', '"quoted" \\ back \u0001 ctl \u007f del   sep \u{1F600} emoji \t tab\n'),
      w('quote"name.txt', 'q\n'),
      w('tab\tname.txt', 't\n'),
      w('.env.local', 'S=1\n'),
      w('web/.env', 'S=2\n'),
      w('node_modules/new/x.js', 'x\n'),
      w('docs/a.md', 'doc\n'),
      { op: 'link', path: 'link-new', target: 'README.md' },
    ],
  },
  {
    name: 'only-denied',
    steps: [...prelude(), ...base, w('.env', 'A=1\n'), w('node_modules/pkg/index.js', 'm\n'), { op: 'init' }, w('.env', 'A=2\n'), w('node_modules/pkg/index.js', 'm2\n'), w('.env.production', 'P=1\n'), w('a/node_modules/x.js', 'x\n')],
  },
  {
    // 새 파일 읽기 상한: 줄 자르기, 여러 바이트 글자 경계, 마지막 줄바꿈 없음, 상한 딱 맞음·1바이트 넘음
    name: 'new-file-limits',
    steps: [
      ...prelude(),
      ...base,
      { op: 'init' },
      fill('big-lines.txt', '줄 하나 가나다라마바사\n', 6000),
      fill('big-oneline.txt', 'a', 100_000),
      fill('big-kor-boundary.txt', '가나다라마바사아자차\n', 4000, 'a'),
      fill('exact.txt', LINE, 1536),
      fill('exact-plus-one.txt', LINE, 1536, '', 'z'),
      fill('exact-plus-newline.txt', LINE, 1536, '', '\n'),
      fill('big-binary-late.bin', 'a', 9000, '', '\u0000'),
      { op: 'write', path: 'binary-in-head.bin', base64: Buffer.concat([Buffer.from('abc\n'), Buffer.from([0]), Buffer.from('def\n')]).toString('base64') },
    ],
  },
  {
    // Buffer.toString('utf8')와 같은 U+FFFD 개수
    name: 'invalid-utf8',
    steps: [
      ...prelude(),
      ...base,
      { op: 'init' },
      b('bad-ff.txt', [0xff, 0xfe, 0x41, 0x0a]),
      b('trunc-3.txt', [0xe2, 0x82, 0x0a]),
      b('trunc-4.txt', [0xf0, 0x90, 0x80, 0x0a]),
      b('overlong.txt', [0xc0, 0x80, 0x0a]),
      b('surrogate.txt', [0xed, 0xa0, 0x80, 0x0a]),
      b('too-big.txt', [0xf4, 0x90, 0x80, 0x80, 0x0a]),
      b('lone-cont.txt', [0x80, 0x80, 0x41, 0x0a]),
      b('mixed-good.txt', [0x41, 0xe2, 0x82, 0xac, 0xff, 0xe2, 0x82, 0xac, 0x0a]),
      b('tail-cut.txt', [0x41, 0x0a, 0xe2, 0x82]),
    ],
  },
  { name: 'many-files', steps: [...prelude(), ...base, { op: 'init' }, ...BULK] },
  {
    // 패치 하나가 200000자를 넘는다 + 글자 수 합이 600000을 넘어 그 뒤 파일은 내용 없이 truncated
    name: 'patch-cap-and-chars-cap',
    steps: [...prelude(), ...base, ...CAPS.map((file) => w(file, 'small\n')), { op: 'init' }, ...CAPS.map((file, i) => fill(file, `${'y'.repeat(59)}\n`, 5000 + i))],
  },
  {
    // 새 파일 여럿이 글자 수 상한에 닿는다
    name: 'new-files-chars-cap',
    steps: [...prelude(), ...base, { op: 'init' }, ...NEWS.map((file) => fill(file, LINE, 1536))],
  },
  // 글자 수 합이 정확히 상한(600000)이면 그 뒤 파일은 읽지 않고, 하나 모자라면 읽는다(`chars >= MAX`의 경계)
  { name: 'chars-exactly-at-cap', steps: [...prelude(), ...base, { op: 'init' }, ...exactCapSteps(600_000)] },
  { name: 'chars-one-under-cap', steps: [...prelude(), ...base, { op: 'init' }, ...exactCapSteps(599_999)] },
  {
    name: 'subdir',
    subdir: 'apps/web',
    steps: [
      ...prelude('apps/web'),
      w('apps/web/index.ts', 'w\n'),
      w('apps/web/한글 폴더/a.ts', 'a\n'),
      w('apps/web/gone.ts', 'gone\n'),
      w('apps/web/.env', 'S=1\n'),
      w('apps/api/main.ts', 'api\n'),
      w('shared/lib.ts', 'lib\n'),
      { op: 'init' },
      w('apps/web/index.ts', 'w2\n'),
      w('apps/web/new.ts', 'n\n'),
      w('apps/web/한글 폴더/b.ts', 'b\n'),
      { op: 'rm', path: 'apps/web/gone.ts' },
      w('apps/web/.env', 'S=2\n'),
      w('apps/api/main.ts', 'api2\n'),
      w('shared/new.ts', 's\n'),
    ],
  },
  { name: 'nested-repo', steps: [...prelude(), ...base, { op: 'init' }, w('README.md', '# edited\n'), w('inner/a.txt', 'a\n'), w('inner/.git/HEAD', 'ref: refs/heads/main\n')] },
  {
    name: 'links-and-dirs',
    steps: [
      ...prelude(),
      ...base,
      w('lib/a.txt', 'a\n'),
      { op: 'link', path: 'tracked-link', target: 'README.md' },
      { op: 'init' },
      { op: 'link', path: 'link-rel', target: 'README.md' },
      { op: 'link', path: 'link-dangling', target: 'no-such-file' },
      { op: 'link', path: 'link-dir', target: 'src' },
      { op: 'link', path: 'link-up', target: '../outside-the-project.txt' },
      { op: 'rm', path: 'tracked-link' },
      { op: 'link', path: 'tracked-link', target: 'keep.txt' },
      { op: 'rm', path: 'lib' },
      { op: 'link', path: 'lib', target: 'src' },
      { op: 'rm', path: 'keep.txt' },
      { op: 'link', path: 'keep.txt', target: 'README.md' },
    ],
  },
  { name: 'unreadable-new-file', steps: [...prelude(), ...base, { op: 'init' }, w('secret.txt', 's\n'), { op: 'chmod', path: 'secret.txt', mode: '000' }, w('README.md', '# edited\n')] },
  {
    name: 'after-checkpoint',
    steps: [...prelude(), ...base, { op: 'init' }, w('second.txt', '2\n'), sh('add', '-A'), sh('-c', 'user.name=x', '-c', 'user.email=x@example.invalid', 'commit', '-q', '-m', 'second'), w('third.txt', '3\n'), w('README.md', '# after\n')],
  },
  {
    name: 'dangerous-config',
    steps: [...prelude(), ...base, { op: 'init' }, w('README.md', '# edited\n'), sh('config', 'filter.evil.clean', 'sh -c "exit 0"')],
  },
];

// ── 세계 만들기 ──────────────────────────────────────────────────────
function git(dir: string, args: string[]): string {
  return execFileSync('git', ['-C', dir, ...args], {
    env: { PATH: process.env.PATH ?? '', HOME: homeDir, LC_ALL: 'C', GIT_TERMINAL_PROMPT: '0', GIT_CONFIG_NOSYSTEM: '1', GIT_AUTHOR_DATE: '2020-01-01T00:00:00Z', GIT_COMMITTER_DATE: '2020-01-01T00:00:00Z' },
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

async function apply(root: string, store: CheckpointStore, step: Step): Promise<void> {
  const at = (relative: string): string => path.join(root, relative);
  switch (step.op) {
    case 'write':
      mkdirSync(path.dirname(at(step.path)), { recursive: true });
      rmSync(at(step.path), { force: true });
      writeFileSync(at(step.path), step.base64 !== undefined ? Buffer.from(step.base64, 'base64') : (step.content ?? ''));
      if (step.mode) chmodSync(at(step.path), parseInt(step.mode, 8));
      break;
    case 'fill':
      mkdirSync(path.dirname(at(step.path)), { recursive: true });
      rmSync(at(step.path), { force: true });
      writeFileSync(at(step.path), `${step.head ?? ''}${step.unit.repeat(step.times)}${step.tail ?? ''}`);
      break;
    case 'mkdir':
      mkdirSync(at(step.path), { recursive: true });
      break;
    case 'link':
      mkdirSync(path.dirname(at(step.path)), { recursive: true });
      symlinkSync(step.target, at(step.path));
      break;
    case 'rm':
      rmSync(at(step.path), { recursive: true, force: true });
      break;
    case 'rename':
      renameSync(at(step.from), at(step.to));
      break;
    case 'chmod':
      chmodSync(at(step.path), parseInt(step.mode, 8));
      break;
    case 'git':
      git(root, step.args);
      break;
    case 'init':
      await store.init('세션 시작');
      break;
  }
}

/** 글자가 20000자를 넘으면 글자는 적지 않고 해시·길이·파일별 요약만 적는다(저장소가 커지지 않게. 어긋나면 요약으로 어디가 다른지 본다) */
const INLINE_MAX = 20_000;
type Outcome =
  | { ok: true; head: boolean; sha256: string; length: number; json?: string; outline: unknown[] }
  | { ok: false; message: string };

const cases: unknown[] = [];
for (const fixture of fixtures) {
  const root = path.join(world, fixture.name);
  mkdirSync(root, { recursive: true });
  const store = new CheckpointStore(root);
  for (const step of fixture.steps) await apply(root, store, step);
  const projectRoot = path.join(root, fixture.subdir ?? '');
  let expected: Outcome;
  try {
    const result = (await nodeLiveChanges(store, projectRoot)) as { head?: string };
    const head = result.head !== undefined;
    if (head) result.head = '<HEAD>';
    const json = JSON.stringify(result);
    const outline = (result as { files: LiveChangeFile[] }).files.map((file) => ({ file: file.file, change: file.change, patchLength: file.patch?.length, binary: file.binary, unsupported: file.unsupported, truncated: file.truncated, added: file.added, removed: file.removed }));
    expected = { ok: true, head, sha256: createHash('sha256').update(json).digest('hex'), length: json.length, ...(json.length <= INLINE_MAX ? { json } : {}), outline };
  } catch (error) {
    expected = { ok: false, message: error instanceof Error ? error.message : String(error) };
  }
  cases.push({ name: fixture.name, subdir: fixture.subdir ?? '', steps: fixture.steps, expected });
  try {
    execFileSync('chmod', ['-R', 'u+rwX', root]);
  } catch {
    // 정리는 최선
  }
}
rmSync(world, { recursive: true, force: true });
writeFileSync(OUT, `${JSON.stringify({ generator: 'gen-live-changes-vectors.ts', cases }, null, 1)}\n`);
console.log(`wrote ${cases.length} cases to ${OUT}`);
