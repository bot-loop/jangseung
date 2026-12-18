/**
 * claude 폴더 신뢰 기록 벡터 생성기(ADR-262, #1537). 기대값은 진짜 TS(`claude-trust.ts`의 export와 `sessions.ts`의 `recordFolderTrust`가 부르는 순서)가 만든다. 손으로 쓰지 않는다.
 *
 * 사례마다 임시 세계(`<BASE>`)에 설정 폴더(`home/.claude.json`)·세션 폴더 루트(`sessions/`)·원본(`src/`)을 만들고 단계(`steps`)를 차례로 돌린다. 단계마다
 * 결과 값(성공 여부·바꿨는가·없어서 못 썼는가·까닭의 머리)과 **그 뒤 설정 파일의 글자 그대로**, 설정 폴더의 파일 목록(임시 파일이 남지 않았는지)을 적는다.
 * Rust(tests/engine_folder_trust.rs)가 같은 세계를 만들어 같은 단계를 돌리고 같은 글자·같은 값을 내는지 견준다.
 *
 * - `trust`: `trustSessionFolder`. `source`: `sourceFolderTrusted`. `untrust`: `untrustSessionFolders`(Rust는 이 사례에서 앞서 적은 것을 거두는 `untrust_recorded`로 견준다.
 *   두 함수는 같지 않다: Node는 그 폴더 아래 모든 키를, Rust는 이 호출이 적은 것만 지운다. 견주는 사례는 둘이 같은 결과를 내는 것만 둔다)
 * - `untrust-folders`: 같은 `untrustSessionFolders`를 Rust의 `untrust_session_folders`(그 폴더 아래 모든 키, Node와 같은 집합, #1936)로 견준다. CLI가 신뢰 창의 답으로
 *   직접 적은 키(이 호출이 적지 않은 키)를 지우는 사례가 여기 있다.
 * - `record`: `sessions.ts`의 `recordFolderTrust`. 그 함수는 세션 객체와 터미널 판정에 묶여 있어 불러 쓸 수 없다. 그 줄들을 아래 `nodeRecord`에 그대로 옮겼다.
 *   옮긴 줄이 갈라지지 않게 시작할 때 `sessions.ts`의 해당 함수 글이 아래 `PINNED`의 해시와 같은지 확인하고 아니면 멈춘다.
 *
 * 다르게 달라질 수밖에 없는 것은 바꿔 적는다: 임시 경로는 `<BASE>`(맥의 `/var`→`/private/var`처럼 기계마다 다른 실제 경로를 쓰기 때문에 만들 때 `realpath`를 쓰고 적을 때 바꾼다).
 * 시스템 오류 글(`ENOENT: …`)과 V8의 JSON 오류 글은 Rust가 같게 낼 수 없어 까닭은 첫 `": "` 앞(머리)만 적는다.
 * 대소문자만 다른 이름에 기대는 사례는 두지 않는다(대소문자를 구분하지 않는 볼륨과 리눅스가 다르다). inode·mtime에 기대는 사례(동시 변경)는 벡터에 두지 않고 Rust 시험이 내용 변경으로 쓴다.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-folder-trust-vectors.ts
 * 임시 폴더만 쓴다. 사용자의 `~/.claude.json`·`~/.claude/`는 읽지도 쓰지도 않는다: 모든 함수에 `configDir`을 임시 폴더로 넘기고, 시작할 때 `HOME`과 설정 위치 환경 변수를 임시 폴더로 바꾼다.
 */
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { execSurfaceChange, sourceFolderTrusted, trustSessionFolder, untrustSessionFolders } from '../../../../apps/studio/lib/server/claude-trust';

const OUT = process.env.VECTOR_OUT ?? path.join(import.meta.dirname, 'folder-trust-vectors.json');

// ── 임시 세계 ────────────────────────────────────────────────────────
const world = realpathSync(mkdtempSync(path.join(tmpdir(), 'ftvec-')));
const fakeHome = path.join(world, 'fake-home');
mkdirSync(fakeHome, { recursive: true });
process.env.HOME = fakeHome;
process.env.JANGSEUNG_CLAUDE_CONFIG_DIR = path.join(world, 'fake-config');
delete process.env.CLAUDE_CONFIG_DIR;
delete process.env.JANGSEUNG_TERMINAL_ENV;
// 안전장치: 설정 위치가 임시 폴더 밖이면 시작하지 않는다
for (const name of ['HOME', 'JANGSEUNG_CLAUDE_CONFIG_DIR']) {
  if (!process.env[name]?.startsWith(world)) {
    console.error(`${name}이 임시 폴더 밖입니다. 사용자의 설정 파일을 건드릴 수 있어 멈춥니다`);
    process.exit(1);
  }
}

// ── 드리프트 보호: 옮긴 함수의 글이 바뀌었는가 ───────────────────────
const sessionsSource = readFileSync(path.join(import.meta.dirname, '../../../../apps/studio/lib/server/sessions.ts'), 'utf8');
function functionText(name: string, async_: boolean): string {
  const head = `${async_ ? 'async ' : ''}function ${name}(`;
  const start = sessionsSource.indexOf(head);
  if (start < 0) throw new Error(`sessions.ts에서 ${name}을 찾지 못했습니다`);
  const end = sessionsSource.indexOf('\n}\n', start);
  return sessionsSource.slice(start, end + 3);
}
const PINNED: Record<string, { async: boolean; sha256: string }> = {
  recordFolderTrust: { async: true, sha256: '22863daabd557e0f505118df4791731ba2d79c6c91ffdd26ba1415b319a6b123' },
  forgetFolderTrust: { async: true, sha256: '7ecca252622bc36ff370e971118b9aca6d7931cdf03e60f3ddf2d08b94a1041b' },
  terminalCliKind: { async: false, sha256: '88ee29d93b2b995be5e47288373a48bd98c868399cbaff4437c8f76a8821cf82' },
  selfAgentTerminal: { async: false, sha256: 'b3160867d62bf0da45fab276fa57900ce3ae1b485ea0baf1d80084df61b3ea72' },
};
for (const [name, pin] of Object.entries(PINNED)) {
  const actual = createHash('sha256').update(functionText(name, pin.async)).digest('hex');
  if (actual !== pin.sha256) {
    console.error(`sessions.ts의 ${name}이 바뀌었습니다(해시 ${actual}). 생성기의 옮긴 줄과 Rust를 고친 뒤 PINNED를 갱신하세요`);
    process.exit(1);
  }
}

// ── 사례 틀 ─────────────────────────────────────────────────────────
interface Layout {
  /** `<BASE>` 아래에 만들 폴더 */
  dirs?: string[];
  /** `.git` 폴더를 둘 폴더 */
  git?: string[];
  files?: Record<string, string>;
  /** 링크 이름 → 대상(`<BASE>`가 들 수 있다) */
  links?: Record<string, string>;
}
type Step =
  | { op: 'trust'; folder: string }
  | { op: 'source'; path: string }
  | { op: 'untrust'; folder: string }
  | { op: 'untrust-folders'; folder: string }
  | { op: 'record'; pairs: [string, string][]; seeded?: boolean };
interface Case {
  name: string;
  /** 설정 파일의 글자(`<BASE>`가 들 수 있다). null이면 파일이 없다 */
  config: string | null;
  layout?: Layout;
  steps: Step[];
}

const fmt = (value: unknown, indent: string | number | undefined, opts: { trailing?: boolean; crlf?: boolean } = {}): string => {
  let body = JSON.stringify(value, null, indent);
  if (opts.crlf) body = body.replace(/\n/g, '\r\n');
  return body + (opts.trailing ? (opts.crlf ? '\r\n' : '\n') : '');
};
const T = (rel: string): Step => ({ op: 'trust', folder: rel });
const U0 = (rel: string): Step => ({ op: 'untrust-folders', folder: rel });
const U = U0;
const S = (rel: string): Step => ({ op: 'source', path: rel });
const standard = (extra: Record<string, unknown> = {}) => ({ numStartups: 3, theme: 'dark', projects: { '/elsewhere/other': { hasTrustDialogAccepted: true, allowedTools: [] }, '<BASE>/src': { hasTrustDialogAccepted: true } }, ...extra });
const withSession: Layout = { dirs: ['sessions/a-1', 'sessions/a-2', 'sessions/a-3'], git: ['src'] };

const cases: Case[] = [];
const add = (name: string, config: string | null, steps: Step[], layout: Layout = withSession): void => {
  cases.push({ name, config, layout, steps });
};

// 들여쓰기·끝 줄바꿈·줄바꿈 꼴
add('indent-2-trailing-newline', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1')]);
add('indent-2-no-trailing-newline', fmt(standard(), 2), [T('sessions/a-1')]);
add('indent-4', fmt(standard(), 4, { trailing: true }), [T('sessions/a-1')]);
add('indent-tab', fmt(standard(), '\t', { trailing: true }), [T('sessions/a-1')]);
add('indent-mixed-space-tab', fmt(standard(), ' \t', { trailing: true }), [T('sessions/a-1')]);
add('indent-10', fmt(standard(), 10, { trailing: true }), [T('sessions/a-1')]);
add('indent-11-truncated-by-stringify-ok', `{\n${' '.repeat(11)}"projects": {}\n}`, [T('sessions/a-1')]);
add('one-line', fmt(standard(), undefined), [T('sessions/a-1')]);
add('one-line-trailing-newline', fmt(standard(), undefined, { trailing: true }), [T('sessions/a-1')]);
add('crlf-indent-2', fmt(standard(), 2, { crlf: true, trailing: true }), [T('sessions/a-1')]);
add('crlf-no-trailing', fmt(standard(), 2, { crlf: true }), [T('sessions/a-1')]);
add('mixed-newlines-ok', `{\r\n  "projects": {\n    "<BASE>/src": {"hasTrustDialogAccepted": true}\n  }\n}\n`, [T('sessions/a-1')]);
add('pretty-then-compact-inner-ok', '{\n  "projects": {"<BASE>/src": {"hasTrustDialogAccepted": true}}\n}\n', [T('sessions/a-1')]);
// 키 순서와 꼴
add('projects-first-key', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true } }, numStartups: 1 }, 2, { trailing: true }), [T('sessions/a-1')]);
add('projects-missing-created-at-end', fmt({ numStartups: 1, theme: 'dark' }, 2, { trailing: true }), [T('sessions/a-1')]);
add('projects-empty-object', fmt({ projects: {} }, 2, { trailing: true }), [T('sessions/a-1')]);
add('projects-empty-object-one-line', '{"projects":{}}', [T('sessions/a-1')]);
add('empty-object-config', '{}', [T('sessions/a-1')]);
add('empty-object-config-newline', '{}\n', [T('sessions/a-1')]);
add('entry-exists-false-flipped-in-place', fmt({ projects: { '<BASE>/sessions/a-1': { allowedTools: ['x'], hasTrustDialogAccepted: false, z: 1 }, '<BASE>/src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-exists-without-field-appended', fmt({ projects: { '<BASE>/sessions/a-1': { allowedTools: ['x'] }, '<BASE>/src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-exists-empty-object', fmt({ projects: { '<BASE>/sessions/a-1': {} } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-already-trusted-unchanged', fmt({ projects: { '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true, k: 1 } } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-field-string-true-replaced', fmt({ projects: { '<BASE>/sessions/a-1': { hasTrustDialogAccepted: 'true' } } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-is-array-replaced', fmt({ projects: { '<BASE>/sessions/a-1': [1, 2] } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-is-null-replaced', fmt({ projects: { '<BASE>/sessions/a-1': null } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('entry-is-string-replaced', fmt({ projects: { '<BASE>/sessions/a-1': 'x' } }, 2, { trailing: true }), [T('sessions/a-1')]);
add('other-projects-with-many-fields', fmt({ projects: { '/a': { hasTrustDialogAccepted: true, history: [{ display: '한글', pastedContents: {} }], mcpServers: {} }, '/b': { hasTrustDialogAccepted: false } }, other: [1, 2, { x: null }] }, 2, { trailing: true }), [T('sessions/a-1')]);
add('integer-like-project-keys-ordered', '{\n  "projects": {\n    "1": {},\n    "20": {},\n    "b": {}\n  }\n}\n', [T('sessions/a-1')]);
add('integer-like-project-keys-unordered-refused', '{\n  "projects": {\n    "b": {},\n    "1": {}\n  }\n}\n', [T('sessions/a-1')]);
add('two-folders-in-a-row', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1'), T('sessions/a-2')]);
add('same-folder-twice-second-unchanged', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1'), T('sessions/a-1')]);
// 읽을 수 없거나 다시 쓸 수 없는 파일
add('config-missing', null, [T('sessions/a-1')]);
add('config-empty-file', '', [T('sessions/a-1')]);
add('config-whitespace-only', '  \n', [T('sessions/a-1')]);
add('config-broken-json', '{"projects": ', [T('sessions/a-1')]);
add('config-trailing-comma', '{"projects": {},}\n', [T('sessions/a-1')]);
add('config-single-quotes', "{'projects': {}}\n", [T('sessions/a-1')]);
add('config-bom', '﻿{"projects":{}}', [T('sessions/a-1')]);
add('config-top-level-array', '[]\n', [T('sessions/a-1')]);
add('config-top-level-null', 'null\n', [T('sessions/a-1')]);
add('config-top-level-string', '"x"\n', [T('sessions/a-1')]);
add('config-top-level-number', '1\n', [T('sessions/a-1')]);
add('projects-is-array', '{"projects":[]}', [T('sessions/a-1')]);
add('projects-is-null', '{"projects":null}', [T('sessions/a-1')]);
add('projects-is-string', '{"projects":"x"}', [T('sessions/a-1')]);
add('duplicate-top-level-key-refused', '{\n  "a": 1,\n  "a": 2,\n  "projects": {}\n}\n', [T('sessions/a-1')]);
add('duplicate-project-key-refused', '{\n  "projects": {\n    "/x": {},\n    "/x": {}\n  }\n}\n', [T('sessions/a-1')]);
add('key-escaped-unicode-ok', '{"projects":{},"\\u00e9":1}', [T('sessions/a-1')]);
add('unicode-raw-ok', fmt({ projects: { '/한글/😀/é': { hasTrustDialogAccepted: true } }, name: 'é😀 \u007f' }, 2, { trailing: true }), [T('sessions/a-1')]);
add('escapes-control-chars-ok', '{"projects":{},"s":"a\\n\\t\\b\\f\\r\\"\\\\\\u0001\\u001f"}', [T('sessions/a-1')]);
add('escape-slash-ok', '{"projects":{},"s":"a\\/b"}', [T('sessions/a-1')]);
add('lone-surrogate-escaped-ok', '{"projects":{},"s":"a\\ud800b","t":"\\udc00"}', [T('sessions/a-1')]);
add('valid-surrogate-pair-escaped-ok', '{"projects":{},"s":"\\ud83d\\ude00"}', [T('sessions/a-1')]);
add('private-use-chars-ok', '{"projects":{},"s":""}', [T('sessions/a-1')]);
add('nul-char-key-ok', '{"projects":{},"\\u0000k":1}', [T('sessions/a-1')]);
add('number-integer-ok', '{"projects":{},"n":100,"m":-5,"z":0}', [T('sessions/a-1')]);
add('number-fraction-ok', '{"projects":{},"n":0.1,"i":123456789.123,"k":1e+21,"j":1e-7,"h":-2.5}', [T('sessions/a-1')]);
add('number-exponent-without-plus-refused', '{"projects":{},"m":1.5e300}', [T('sessions/a-1')]);
add('number-trailing-zero-refused', '{"projects":{},"n":1.0}', [T('sessions/a-1')]);
add('number-big-int-refused', '{"projects":{},"n":12345678901234567890}', [T('sessions/a-1')]);
add('number-exponent-form-refused', '{"projects":{},"n":1E5}', [T('sessions/a-1')]);
add('number-negative-zero-refused', '{"projects":{},"n":-0}', [T('sessions/a-1')]);
add('number-infinity-refused', '{"projects":{},"n":1e999}', [T('sessions/a-1')]);
add('number-max-safe-ok', '{"projects":{},"n":9007199254740991}', [T('sessions/a-1')]);
add('number-above-max-safe-refused', '{"projects":{},"m":9007199254740993}', [T('sessions/a-1')]);
add('proto-key-ok', '{"projects":{},"__proto__":{"x":1}}', [T('sessions/a-1')]);
add('nested-deep-ok', `{"projects":{},"d":${'['.repeat(50)}${']'.repeat(50)}}`, [T('sessions/a-1')]);
add('whitespace-variants-ok', '{"projects" : {}}', [T('sessions/a-1')]);
// 같은 값의 토큰 열이면 이스케이프 꼴·공백이 달라도 쓴다(ADR-370, #1946). 값이 달라질 수 있는 것(숫자 글자·중복 키·키 순서)은 그대로 거절한다
const flags = (body: string): string => `{\n  "cachedFeatureFlags": {\n    "a": "x \\u2014 y \u2014 z",\n    "b": ${body}\n  },\n  "projects": {}\n}\n`;
add('tokens-mixed-escape-and-raw-ok', flags('"\\u2588 \u2591 \\u00B7 \\/ \\uD83D\\uDE00 \ud83d\ude00"'), [T('sessions/a-1')]);
add('tokens-mixed-escape-then-untrust-ok', flags('"\\u2588 \u2591"'), [T('sessions/a-1'), { op: 'untrust', folder: 'sessions/a-1' }]);
add('tokens-mixed-escape-then-untrust-folders-ok', flags('"\\u2588 \u2591"'), [T('sessions/a-1'), U0('sessions/a-1')]);
add('tokens-escape-only-folders-untrust-ok', '{\n  "s": "\\u2014\\/",\n  "projects": {\n    "<BASE>/sessions/a-1": {\n      "hasTrustDialogAccepted": true\n    }\n  }\n}\n', [U0('sessions/a-1')]);
add('tokens-upper-hex-and-lone-surrogate-ok', '{"projects":{},"s":"\\u00E9\\ud800x\\uDC00","t":"\\uD800\\uDC00"}', [T('sessions/a-1')]);
add('tokens-tab-indent-escapes-ok', '{\n\t"s": "a\\/b\\u2014",\n\t"projects": {}\n}\n', [T('sessions/a-1')]);
add('tokens-crlf-escapes-ok', '{\r\n  "s": "\\u2014",\r\n  "projects": {}\r\n}\r\n', [T('sessions/a-1')]);
add('tokens-no-trailing-newline-escapes-ok', '{\n  "s": "\\u2014",\n  "projects": {}\n}', [T('sessions/a-1')]);
add('tokens-odd-spacing-ok', '{ "s" : "x" ,\n "projects" : { } }\n', [T('sessions/a-1')]);
add('tokens-escaped-key-ok', '{"\\u0070rojects":{},"\\u00e9":1}', [T('sessions/a-1')]);
add('tokens-number-fraction-zero-refused', flags('0.10'), [T('sessions/a-1')]);
add('tokens-number-exponent-refused', flags('1e5'), [T('sessions/a-1')]);
add('tokens-number-negative-zero-refused', flags('-0'), [T('sessions/a-1')]);
add('tokens-number-big-int-refused', flags('12345678901234567890'), [T('sessions/a-1')]);
add('tokens-number-refused-then-untrust-folders-refused', flags('1.0'), [U0('sessions/a-1')]);
add('tokens-duplicate-key-with-escapes-refused', '{"a":1,"\\u0061":2,"projects":{}}', [T('sessions/a-1')]);
add('tokens-integer-key-order-refused', '{"projects":{},"b":1,"1":2}', [T('sessions/a-1')]);
add('tokens-truncated-refused', '{"projects":{},"s":"\\u2014"', [T('sessions/a-1')]);
add('tokens-bom-with-escapes-refused', '\ufeff{"projects":{},"s":"\\u2014"}', [T('sessions/a-1')]);
// 세션 폴더 자리
add('folder-outside-root', fmt(standard(), 2, { trailing: true }), [T('src')]);
add('folder-is-root', fmt(standard(), 2, { trailing: true }), [T('sessions')]);
add('folder-missing', fmt(standard(), 2, { trailing: true }), [T('sessions/nope')]);
add('folder-is-file', fmt(standard(), 2, { trailing: true }), [T('sessions/file')], { dirs: ['sessions'], files: { 'sessions/file': 'x' } });
add('folder-dotdot-escapes', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1/../../src')]);
add('folder-dotdot-stays-inside-different-spelling', fmt(standard(), 2, { trailing: true }), [T('sessions/a-2/../a-1')]);
add('folder-is-symlink-inside-root', fmt(standard(), 2, { trailing: true }), [T('sessions/link')], { dirs: ['sessions/real'], links: { 'sessions/link': '<BASE>/sessions/real' } });
add('folder-is-symlink-to-outside', fmt(standard(), 2, { trailing: true }), [T('sessions/out')], { dirs: ['sessions', 'elsewhere'], links: { 'sessions/out': '<BASE>/elsewhere' } });
add('folder-below-symlinked-parent', fmt(standard(), 2, { trailing: true }), [T('sessions/ln/child')], { dirs: ['sessions', 'sessions/real/child'], links: { 'sessions/ln': '<BASE>/sessions/real' } });
add('folder-nested-inside-root', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1/work')], { dirs: ['sessions/a-1/work'] });
add('folder-trailing-slash', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1/')]);
add('folder-name-with-space-and-korean', fmt(standard(), 2, { trailing: true }), [T('sessions/한글 폴더')], { dirs: ['sessions/한글 폴더'] });
add('folder-empty-string', fmt(standard(), 2, { trailing: true }), [T('')]);
// 원본 폴더를 믿었는가
add('source-trusted-exact', fmt(standard(), 2, { trailing: true }), [S('src')]);
add('source-trusted-via-git-root-parent', fmt({ projects: { '<BASE>/repo': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('repo/pkg/app')], { dirs: ['repo/pkg/app'], git: ['repo'] });
add('source-subfolder-trusted-but-repo-root-is-not-needed', fmt({ projects: { '<BASE>/repo/pkg/app': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('repo/pkg/app')], { dirs: ['repo/pkg/app'], git: ['repo'] });
add('source-parent-trusted-but-not-a-repo-is-not-enough', fmt({ projects: { '<BASE>/plain': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('plain/sub')], { dirs: ['plain/sub'] });
add('source-parent-outside-repo-trusted-is-not-enough', fmt({ projects: { '<BASE>/outer': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('outer/repo/pkg')], { dirs: ['outer/repo/pkg'], git: ['outer/repo'] });
add('source-nearest-repo-only', fmt({ projects: { '<BASE>/outer': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('outer/inner/pkg')], { dirs: ['outer/inner/pkg'], git: ['outer', 'outer/inner'] });
add('source-git-is-a-file', fmt({ projects: { '<BASE>/repo': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('repo/pkg')], { dirs: ['repo/pkg'], files: { 'repo/.git': 'gitdir: x\n' } });
add('source-not-trusted-no-entry', fmt({ projects: { '/elsewhere': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('src')]);
add('source-field-false', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: false } } }, 2, { trailing: true }), [S('src')]);
add('source-field-string-true', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: 'true' } } }, 2, { trailing: true }), [S('src')]);
add('source-field-one', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: 1 } } }, 2, { trailing: true }), [S('src')]);
add('source-entry-is-array', fmt({ projects: { '<BASE>/src': [true] } }, 2, { trailing: true }), [S('src')]);
add('source-key-trailing-slash-is-not-a-match', fmt({ projects: { '<BASE>/src/': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('src')]);
add('source-key-parent-with-dotdot-is-not-a-match', fmt({ projects: { '<BASE>/sessions/../src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('src')]);
add('source-config-missing', null, [S('src')]);
add('source-config-broken', '{"projects":', [S('src')]);
add('source-config-array', '[]', [S('src')]);
add('source-projects-missing', '{}', [S('src')]);
add('source-projects-array', '{"projects":[]}', [S('src')]);
add('source-duplicate-key-last-wins-true', '{"projects":{"<BASE>/src":{"hasTrustDialogAccepted":false},"<BASE>/src":{"hasTrustDialogAccepted":true}}}', [S('src')]);
add('source-duplicate-key-last-wins-false', '{"projects":{"<BASE>/src":{"hasTrustDialogAccepted":true},"<BASE>/src":{"hasTrustDialogAccepted":false}}}', [S('src')]);
add('source-duplicate-field-last-wins', '{"projects":{"<BASE>/src":{"hasTrustDialogAccepted":true,"hasTrustDialogAccepted":false}}}', [S('src')]);
add('source-not-reserializable-still-readable', '{ "projects" :{"<BASE>/src":{"hasTrustDialogAccepted":true}}, "n": 1.0 }', [S('src')]);
add('source-folder-missing', fmt(standard(), 2, { trailing: true }), [S('nope')]);
add('source-symlinked-source-uses-real-path', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('srclink')], { git: ['src'], links: { srclink: '<BASE>/src' } });
add('source-symlink-key-is-not-a-match', fmt({ projects: { '<BASE>/srclink': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [S('srclink')], { git: ['src'], links: { srclink: '<BASE>/src' } });
// 거두기: 적은 것만(둘이 같은 결과를 내는 사례)
add('trust-then-untrust-restores-with-projects-created', fmt({ numStartups: 1 }, 2, { trailing: true }), [T('sessions/a-1'), { op: 'untrust', folder: 'sessions/a-1' }]);
add('trust-then-untrust-keeps-other-projects', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1'), T('sessions/a-2'), { op: 'untrust', folder: 'sessions/a-1' }]);
add('trust-then-untrust-all-three', fmt(standard(), 4, { trailing: true }), [T('sessions/a-1'), T('sessions/a-2'), T('sessions/a-3'), { op: 'untrust', folder: 'sessions/a-1' }, { op: 'untrust', folder: 'sessions/a-2' }, { op: 'untrust', folder: 'sessions/a-3' }]);
add('untrust-never-trusted-is-unchanged', fmt(standard(), 2, { trailing: true }), [{ op: 'untrust', folder: 'sessions/a-1' }]);
add('untrust-config-missing', null, [{ op: 'untrust', folder: 'sessions/a-1' }]);
add('untrust-config-broken', '{"projects":', [{ op: 'untrust', folder: 'sessions/a-1' }]);
add('untrust-twice-second-unchanged', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1'), { op: 'untrust', folder: 'sessions/a-1' }, { op: 'untrust', folder: 'sessions/a-1' }]);
add('untrust-tab-indent-one-line-crlf-mix', fmt(standard(), '\t', { trailing: true }), [T('sessions/a-1'), { op: 'untrust', folder: 'sessions/a-1' }]);
add('untrust-one-line', fmt(standard(), undefined), [T('sessions/a-1'), { op: 'untrust', folder: 'sessions/a-1' }]);
// 거두기: 그 폴더 아래 모든 키(CLI가 신뢰 창의 답으로 직접 적은 키, #1936)
const cli = (keys: Record<string, unknown>) => ({ numStartups: 3, projects: { '/elsewhere/other': { hasTrustDialogAccepted: true }, ...keys, '<BASE>/src': { hasTrustDialogAccepted: true } } });
add('folders-cli-key-exact-removed', fmt(cli({ '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true, allowedTools: [] } }), 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-cli-key-case-folded-removed', fmt(cli({ '<BASE>/Sessions/A-1': { hasTrustDialogAccepted: true } }), 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-children-removed-siblings-kept', fmt(cli({ '<BASE>/sessions/a-1/sub': {}, '<BASE>/sessions/a-1/sub/deeper': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-10': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-2': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-1-x': {} }), 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-nfd-key-removed', fmt(cli({ '<BASE>/sessions/cafe\u0301': { hasTrustDialogAccepted: true } }), 2, { trailing: true }), [U('sessions/caf\u00e9')], { dirs: ['sessions/caf\u00e9'], git: ['src'] });
add('folders-folder-missing-lexical-removed', fmt(cli({ '<BASE>/sessions/a-9': { hasTrustDialogAccepted: true } }), 2, { trailing: true }), [U('sessions/a-9')]);
add('folders-folder-links-inside-real-key-removed', fmt(cli({ '<BASE>/sessions/real-a-1': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-1': {} }), 2, { trailing: true }), [U('sessions/a-1')], { dirs: ['sessions/real-a-1'], git: ['src'], links: { 'sessions/a-1': '<BASE>/sessions/real-a-1' } });
add('folders-folder-links-outside-real-key-kept', fmt(cli({ '<BASE>/outside/x': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } }), 2, { trailing: true }), [U('sessions/a-1')], { dirs: ['sessions', 'outside/x'], git: ['src'], links: { 'sessions/a-1': '<BASE>/outside/x' } });
add('folders-outside-root-refused', fmt(cli({ '<BASE>/src/x': {} }), 2, { trailing: true }), [U('src')]);
add('folders-root-itself-refused', fmt(cli({ '<BASE>/sessions': {} }), 2, { trailing: true }), [U('sessions')]);
add('folders-nothing-matches-unchanged', fmt(cli({}), 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-only-key-leaves-empty-projects', fmt({ projects: { '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-crlf-indent-4', fmt(cli({ '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } }), 4, { crlf: true, trailing: true }), [U('sessions/a-1')]);
add('folders-tab-indent', fmt(cli({ '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } }), '\t', { trailing: true }), [U('sessions/a-1')]);
add('folders-one-line', fmt(cli({ '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } }), undefined), [U('sessions/a-1')]);
add('folders-number-precision-refused', '{\n  "n": 1.0,\n  "projects": {\n    "<BASE>/sessions/a-1": {}\n  }\n}\n', [U('sessions/a-1')]);
add('folders-config-missing', null, [U('sessions/a-1')]);
add('folders-config-broken', '{"projects":', [U('sessions/a-1')]);
add('folders-dotdot-double-slash-trailing-keys', fmt(cli({ '<BASE>/sessions/a-1/../../other/proj': { hasTrustDialogAccepted: true }, '<BASE>/sessions//a-1': {}, '<BASE>/sessions/a-1/': {}, '<BASE>/sessions/./a-1': {} }), 2, { trailing: true }), [U('sessions/a-1')]);
add('folders-proto-key-kept', '{\n  "projects": {\n    "__proto__": {},\n    "<BASE>/sessions/a-1": {}\n  }\n}\n', [U('sessions/a-1')]);
add('folders-dotted-capital-i-and-sigma-keys', fmt(cli({ '<BASE>/sessions/İ-1': {}, '<BASE>/sessions/i̇-1': {}, '<BASE>/sessions/ΟΔΟΣ': {}, '<BASE>/sessions/οδος': {} }), 2, { trailing: true }), [U('sessions/i̇-1'), U('sessions/οδος')], { dirs: ['sessions/i̇-1', 'sessions/οδος'], git: ['src'] });
add('folders-trust-then-untrust-folders', fmt(standard(), 2, { trailing: true }), [T('sessions/a-1'), T('sessions/a-2'), U('sessions/a-1'), U('sessions/a-1')]);
// 쓰기 흐름 전체(recordFolderTrust)
const trustedSrc = fmt({ numStartups: 2, projects: { '<BASE>/src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true });
const srcGit: Layout = { dirs: ['sessions/a-1', 'sessions/a-1/pkg', 'src/pkg'], git: ['src'] };
add('record-trusted-source-writes', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-config-missing-silent', null, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-source-not-trusted-silent', fmt({ projects: { '/x': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-config-broken-notice', '{"projects":', [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-config-unwritable-shape-notice', '{ "projects":{"<BASE>/src":{"hasTrustDialogAccepted":true}}, "n": 1.0 }', [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-seeded-writes-nothing', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']], seeded: true }], srcGit);
add('record-monorepo-both-pairs', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true }, '<BASE>/src/pkg': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [{ op: 'record', pairs: [['sessions/a-1', 'src'], ['sessions/a-1/pkg', 'src/pkg']] }], srcGit);
add('record-monorepo-second-source-not-trusted-writes-nothing', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src'], ['sessions/a-1/pkg', 'other']] }], { ...srcGit, dirs: [...(srcGit.dirs ?? []), 'other'] });
add('record-duplicate-work-pairs-dedupe-last-wins', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src/pkg'], ['sessions/a-1', 'src']] }], srcGit);
add('record-exec-surface-differs-notice', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'sessions/a-1/.claude/settings.json': '{"hooks":{}}', 'src/.claude/settings.json': '{}' } });
add('record-exec-surface-same-ok', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'sessions/a-1/.claude/settings.json': '{}', 'src/.claude/settings.json': '{}', 'sessions/a-1/.mcp.json': '{"m":1}', 'src/.mcp.json': '{"m":1}' } });
add('record-exec-surface-only-in-source-ok', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'src/.claude/settings.local.json': '{}' } });
add('record-exec-surface-only-in-work-differs', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'sessions/a-1/.mcp.json': '{}' } });
add('record-exec-surface-symlink-differs', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'src/target.json': '{}' }, links: { 'sessions/a-1/.mcp.json': '<BASE>/src/target.json' } });
add('record-exec-surface-dir-is-symlink-differs', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, files: { 'src/.claude/settings.json': '{}' }, links: { 'sessions/a-1/.claude': '<BASE>/src/.claude' } });
add('record-exec-surface-source-is-directory-differs', trustedSrc, [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], { ...srcGit, dirs: [...(srcGit.dirs ?? []), 'src/.mcp.json'], files: { 'sessions/a-1/.mcp.json': '{}' } });
add('record-folder-outside-root-fails-with-notice', trustedSrc, [{ op: 'record', pairs: [['src', 'src']] }], srcGit);
add('record-first-pair-written-second-fails', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true }, '<BASE>/elsewhere': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [{ op: 'record', pairs: [['sessions/a-1', 'src'], ['elsewhere', 'elsewhere']] }], { ...srcGit, dirs: [...(srcGit.dirs ?? []), 'elsewhere'] });
add('record-already-trusted-session-folder', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true }, '<BASE>/sessions/a-1': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [{ op: 'record', pairs: [['sessions/a-1', 'src']] }], srcGit);
add('record-source-in-parent-repo-root-trusted', fmt({ projects: { '<BASE>/src': { hasTrustDialogAccepted: true } } }, 2, { trailing: true }), [{ op: 'record', pairs: [['sessions/a-1', 'src/pkg']] }], srcGit);

// ── Node가 하는 일 ──────────────────────────────────────────────────
function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** `sessions.ts`의 `recordFolderTrust`에서 터미널 판정을 뺀 줄들을 그대로 옮겼다(PINNED가 원본이 바뀌면 멈춘다) */
async function nodeRecord(root: string, configDir: string, seeded: boolean, folders: readonly (readonly [work: string, source: string])[]): Promise<{ folderTrust?: { recorded: true } | { recorded: false; reason: string }; notices: string[] }> {
  const session: { folderTrust?: { recorded: true } | { recorded: false; reason: string } } = {};
  const notices: string[] = [];
  const emit = (_s: unknown, event: { text: string }): void => {
    notices.push(event.text);
  };
  const sessionsRoot = (): string => root;
  try {
    if (seeded) {
      session.folderTrust = { recorded: false, reason: '다른 세션에서 이어받은 세션이라(에이전트가 쓴 내용이 섞여 있다) 폴더 신뢰를 적지 않았습니다' };
      return { ...session, notices };
    }
    const pairs = [...new Map(folders.map(([work, original]) => [work, original] as const))];
    for (const [, original] of pairs) {
      const source = await sourceFolderTrusted(original, { configDir, sessionsRoot: sessionsRoot() });
      if (source.trusted) continue;
      session.folderTrust = { recorded: false, reason: source.reason };
      if (!source.missing && !source.notTrusted) {
        emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${source.reason})` });
      }
      return { ...session, notices };
    }
    for (const [folder, original] of pairs) {
      const changed = await execSurfaceChange(folder, original);
      if (changed) {
        const reason = `세션 폴더의 ${changed}이(가) 원본과 달라 신뢰를 적지 않았습니다`;
        session.folderTrust = { recorded: false, reason };
        emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 않았습니다. 터미널에서 claude가 폴더 신뢰를 물으면 확인하고 고르세요 (${reason})` });
        return { ...session, notices };
      }
    }
    let failure: { reason: string; missing?: true } | undefined;
    for (const [folder] of pairs) {
      const result = await trustSessionFolder(folder, { sessionsRoot: sessionsRoot(), configDir });
      if (!result.ok) failure ??= { reason: result.reason, ...(result.missing ? { missing: true as const } : {}) };
    }
    if (failure === undefined) {
      session.folderTrust = { recorded: true };
      return { ...session, notices };
    }
    session.folderTrust = { recorded: false, reason: failure.reason };
    if (!failure.missing) {
      emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${failure.reason})` });
    }
  } catch (error) {
    session.folderTrust = { recorded: false, reason: describe(error) };
    emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${describe(error)})` });
  }
  return { ...session, notices };
}

// ── 돌리기 ──────────────────────────────────────────────────────────
const head = (text: string): string => text.split(': ')[0] ?? text;

function build(base: string, layout: Layout, config: string | null): void {
  const sub = (text: string): string => text.split('<BASE>').join(base);
  mkdirSync(path.join(base, 'home'), { recursive: true });
  for (const dir of ['sessions', 'src', ...(layout.dirs ?? [])]) mkdirSync(path.join(base, dir), { recursive: true });
  for (const dir of layout.git ?? []) mkdirSync(path.join(base, dir, '.git'), { recursive: true });
  for (const [rel, content] of Object.entries(layout.files ?? {})) {
    mkdirSync(path.dirname(path.join(base, rel)), { recursive: true });
    writeFileSync(path.join(base, rel), content);
  }
  for (const [rel, target] of Object.entries(layout.links ?? {})) {
    mkdirSync(path.dirname(path.join(base, rel)), { recursive: true });
    symlinkSync(sub(target), path.join(base, rel));
  }
  if (config !== null) writeFileSync(path.join(base, 'home', '.claude.json'), sub(config));
}

const results: unknown[] = [];
let index = 0;
for (const testCase of cases) {
  const base = path.join(world, `c${String(index).padStart(3, '0')}`);
  index += 1;
  mkdirSync(base, { recursive: true });
  const layout = testCase.layout ?? withSession;
  build(base, layout, testCase.config);
  const unsub = (text: string): string => text.split(base).join('<BASE>');
  const configDir = path.join(base, 'home');
  const sessions = path.join(base, 'sessions');
  const abs = (rel: string): string => {
    // 끝 슬래시·`..`는 글자 그대로 넘긴다(`path.join`이 정리하므로 이어 붙인다)
    return rel === '' ? '' : `${base}/${rel}`;
  };
  const snapshot = (): { file: string | null; files: string[] } => {
    let file: string | null = null;
    try {
      file = unsub(readFileSync(path.join(configDir, '.claude.json'), 'utf8'));
    } catch {
      file = null;
    }
    return { file, files: readdirSync(configDir).sort() };
  };
  const steps: unknown[] = [];
  const configText = testCase.config === null ? null : testCase.config;
  for (const step of testCase.steps) {
    if (step.op === 'trust') {
      const r = await trustSessionFolder(abs(step.folder), { sessionsRoot: sessions, configDir });
      steps.push({ op: 'trust', ...(r.ok ? { ok: true, changed: r.changed } : { ok: false, reason: head(unsub(r.reason)), missing: r.missing === true }), ...snapshot() });
    } else if (step.op === 'untrust-folders') {
      const r = await untrustSessionFolders(abs(step.folder), { sessionsRoot: sessions, configDir });
      steps.push({ op: 'untrust-folders', ...(r.ok ? { ok: true, changed: r.changed } : { ok: false, reason: head(unsub(r.reason)), missing: r.missing === true }), ...snapshot() });
    } else if (step.op === 'untrust') {
      const r = await untrustSessionFolders(abs(step.folder), { sessionsRoot: sessions, configDir });
      steps.push({ op: 'untrust', ...(r.ok ? { ok: true, changed: r.changed } : { ok: false, reason: head(unsub(r.reason)), missing: r.missing === true }), ...snapshot() });
    } else if (step.op === 'source') {
      const r = await sourceFolderTrusted(abs(step.path), { configDir, sessionsRoot: sessions });
      steps.push({ op: 'source', ...(r.trusted ? { trusted: true } : { trusted: false, reason: head(unsub(r.reason)), missing: r.missing === true, notTrusted: r.notTrusted === true }), ...snapshot() });
    } else {
      const r = await nodeRecord(sessions, configDir, step.seeded === true, step.pairs.map(([w, s]) => [abs(w), abs(s)] as const));
      const folderTrust = r.folderTrust === undefined ? null : r.folderTrust.recorded ? { recorded: true } : { recorded: false, reason: head(unsub(r.folderTrust.reason)) };
      steps.push({ op: 'record', folderTrust, notices: r.notices.map((n) => head(unsub(n))), ...snapshot() });
    }
  }
  results.push({ name: testCase.name, config: configText, layout, steps: testCase.steps, expected: steps });
}

// ── Node 쪽에서 찾았다가 좁힌 틈(#1539) ──────────────────────────────
// 설정 파일에 UTF-8이 아닌 바이트가 있으면 Node도 쓰지 않고 바이트를 그대로 둔다(예전에는 U+FFFD로 바꿔 읽고 그대로 다시 써서 원래 바이트를 잃었다)
const gapBase = path.join(world, 'gap-invalid-utf8');
build(gapBase, withSession, null);
const gapFile = path.join(gapBase, 'home', '.claude.json');
writeFileSync(gapFile, Buffer.concat([Buffer.from('{"projects":{},"note":"'), Buffer.from([0xff, 0xfe]), Buffer.from('"}')]));
const gapResult = await trustSessionFolder(path.join(gapBase, 'sessions/a-1'), { sessionsRoot: path.join(gapBase, 'sessions'), configDir: path.join(gapBase, 'home') });
const gapAfter = readFileSync(gapFile);
const gaps = { invalidUtf8Refused: { ok: gapResult.ok, bytesBefore: [0xff, 0xfe], containsOriginalBytes: gapAfter.includes(Buffer.from([0xff, 0xfe])), containsReplacementChar: gapAfter.includes(Buffer.from([0xef, 0xbf, 0xbd])) } };

rmSync(world, { recursive: true, force: true });
writeFileSync(OUT, `${JSON.stringify({ cases: results, gaps }, null, 1)}\n`);
console.log(`사례 ${results.length}개 → ${OUT}`);
