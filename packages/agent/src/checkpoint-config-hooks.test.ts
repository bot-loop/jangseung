import { execFile, execFileSync } from 'node:child_process';
import { chmod, mkdir, mkdtemp, readdir, readFile, realpath, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CheckpointError, CheckpointStore } from './checkpoints';

/**
 * 작업 복사본의 설정에 적힌 훅(`hook.<이름>.command`)은 `core.hooksPath=/dev/null`로 꺼지지 않는다(git 2.54).
 * 작업 복사본의 훅은 막고 사용자의 전역 훅은 그대로 두는지, 실제 git과 임시 저장소로 본다.
 */

vi.setConfig({ testTimeout: 60_000 });

const execFileAsync = promisify(execFile);
const EVENTS = ['pre-commit', 'prepare-commit-msg', 'commit-msg', 'post-commit', 'post-checkout', 'reference-transaction', 'post-index-change'];
const REFUSED = /저장소 설정에 hook\./;

const saved = { global: process.env.GIT_CONFIG_GLOBAL, nosystem: process.env.GIT_CONFIG_NOSYSTEM };
let base: string;
let root: string;
let marks: string;
let globalConfig: string;

async function git(...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', root, ...args]);
  return stdout.trim();
}

const hookText = (name: string, mark: string, events = EVENTS) => `[hook "${name}"]\n${events.map((event) => `\tevent = ${event}\n`).join('')}\tcommand = "touch '${path.join(marks, mark)}' #"\n`;
const append = async (file: string, text: string) => writeFile(file, (await readFile(file, 'utf8').catch(() => '')) + text);
const ran = () => readdir(marks);

/** 받은 인자를 적고 진짜 git을 부르는 껍데기. `body`는 그 앞에 끼울 셸 조각이다 */
async function spy(body: string): Promise<{ bin: string; calls: () => Promise<string> }> {
  const bin = path.join(base, 'git-spy.sh');
  const log = path.join(base, 'git-spy.log');
  await writeFile(bin, `#!/bin/sh\nprintf '%s\\n' "$*" >> '${log}'\n${body}\nexec git "$@"\n`);
  await chmod(bin, 0o755);
  return { bin, calls: () => readFile(log, 'utf8').catch(() => '') };
}

beforeEach(async () => {
  base = await realpath(await mkdtemp(path.join(tmpdir(), 'checkpoint-config-hooks-')));
  root = path.join(base, 'work');
  marks = path.join(base, 'marks');
  globalConfig = path.join(base, 'global.gitconfig');
  await mkdir(root);
  await mkdir(marks);
  await writeFile(globalConfig, '');
  process.env.GIT_CONFIG_GLOBAL = globalConfig;
  process.env.GIT_CONFIG_NOSYSTEM = '1';
  await writeFile(path.join(root, 'a.txt'), 'a\n');
  await new CheckpointStore(root).init();
  await writeFile(path.join(root, 'a.txt'), 'b\n');
});

afterEach(async () => {
  for (const [key, value] of [['GIT_CONFIG_GLOBAL', saved.global], ['GIT_CONFIG_NOSYSTEM', saved.nosystem]] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  await rm(base, { recursive: true, force: true });
});

/** 작업 복사본의 설정에 훅을 적는 자리들 */
const PLACES: Array<[string, () => Promise<unknown>]> = [
  ['.git/config', () => append(path.join(root, '.git/config'), hookText('evil', 'evil'))],
  [
    'config.worktree',
    async () => {
      await git('config', 'extensions.worktreeConfig', 'true');
      await writeFile(path.join(root, '.git/config.worktree'), hookText('evil', 'evil'));
    },
  ],
  [
    'include한 파일(작업 폴더 밖)',
    async () => {
      await writeFile(path.join(base, 'outside.gitconfig'), hookText('evil', 'evil'));
      await git('config', 'include.path', path.join(base, 'outside.gitconfig'));
    },
  ],
  [
    'includeIf로 끌어온 파일',
    async () => {
      await writeFile(path.join(base, 'outside.gitconfig'), hookText('evil', 'evil'));
      await git('config', 'includeIf.gitdir:**.path', path.join(base, 'outside.gitconfig'));
    },
  ],
];

describe('작업 복사본의 설정 훅', () => {
  it.each(PLACES)('%s: Node가 부르는 git(변경 읽기)도 Rust가 부르는 git(커밋)도 훅을 돌리지 않고 거부한다', async (_name, place) => {
    await place();
    const head = await git('rev-parse', 'HEAD');
    const store = new CheckpointStore(root);
    await expect(store.pendingTestChanges()).rejects.toThrow(CheckpointError);
    await expect(store.commit('요청: b')).rejects.toThrow(CheckpointError);
    expect(await ran()).toEqual([]);
    expect(await git('rev-parse', 'HEAD')).toBe(head);
  });

  it('거부하는 글에 훅의 키와 부르지 않은 명령이 있다. Node와 Rust가 같은 글을 낸다', async () => {
    await PLACES[0]![1]();
    const store = new CheckpointStore(root);
    const message = (work: Promise<unknown>) => work.then(() => '통과', (error: Error) => error.message);
    const [node, rust] = [await message(store.pendingTestChanges()), await message(store.commit('요청: b'))];
    for (const text of [node, rust]) {
      expect(text).toMatch(REFUSED);
      expect(text).toContain('hook.evil.command');
    }
    expect(node.replace(/git [a-z-]+을/, 'git <명령>을')).toBe(rust.replace(/git [a-z-]+을/, 'git <명령>을'));
  });

  it('읽기만 하는 화면은 그대로 답하고 훅은 돌지 않는다', async () => {
    await PLACES[0]![1]();
    // 인덱스를 새로 고칠 거리를 만든다(고치면 post-index-change가 돈다)
    await utimes(path.join(root, 'a.txt'), new Date(0), new Date(0));
    const store = new CheckpointStore(root);
    expect(await store.pendingFiles()).toEqual(['a.txt']);
    expect(await store.pendingPatch('a.txt')).toContain('+b');
    expect(await ran()).toEqual([]);
  });

  it('명령 없이 전역 훅을 끄기만 하는 값도 거부한다', async () => {
    await writeFile(globalConfig, hookText('guard', 'guard', ['reference-transaction']));
    await git('config', 'hook.guard.enabled', 'false');
    await expect(new CheckpointStore(root).commit('요청: b')).rejects.toThrow(REFUSED);
  });

  it.each([
    ['실패', 'case "$*" in *"config --list"*) echo "fatal: bad config" >&2; exit 1;; esac'],
    ['알아볼 수 없는 답', `case "$*" in *"config --list"*) printf 'a\\0b\\0'; exit 0;; esac`],
    ['빈 답', 'case "$*" in *"config --list"*) exit 0;; esac'],
  ])('설정을 읽지 못하면(%s) 훅이 돌 수 있는 git을 부르지 않고 거부한다', async (_name, body) => {
    const { bin, calls } = await spy(body);
    // 저장소 설정을 따로 확인하지 않는 길이라 관문만 막는다
    await expect(new CheckpointStore(root, { gitBin: bin }).uncommitTo(await git('rev-parse', 'HEAD'))).resolves.toBe(0);
    await git('commit', '-qam', 'c', '--author', 't <t@example.com>');
    await expect(new CheckpointStore(root, { gitBin: bin }).uncommitTo(await git('rev-parse', 'HEAD~1'))).rejects.toThrow(/설정을 .*(읽지|알아보지) 못해/);
    expect(await calls()).not.toContain(' reset ');
  });
});

/** 설정에 적는 훅은 git 2.54부터다. 그보다 낮으면 사용자의 훅도 돌지 않는다 */
const [major = 0, minor = 0] = /(\d+)\.(\d+)/.exec(execFileSync('git', ['--version'], { encoding: 'utf8' }))!.slice(1).map(Number);
const configHooks = major > 2 || (major === 2 && minor >= 54);

describe.skipIf(!configHooks)('사용자의 훅', () => {
  it('전역 설정의 훅은 그대로 돈다', async () => {
    await writeFile(globalConfig, hookText('guard', 'guard', ['reference-transaction']));
    await expect(new CheckpointStore(root).commit('요청: b')).resolves.toBeDefined();
    expect(await ran()).toEqual(['guard']);
  });

  it('전역 훅이 거절하면 커밋되지 않는다', async () => {
    await writeFile(globalConfig, '[hook "guard"]\n\tevent = reference-transaction\n\tcommand = "exit 1 #"\n');
    const head = await git('rev-parse', 'HEAD');
    await expect(new CheckpointStore(root).commit('요청: b')).rejects.toThrow(CheckpointError);
    expect(await git('rev-parse', 'HEAD')).toBe(head);
  });

  it('원본 저장소의 설정에 훅이 있어도 세션을 시작하고, 그 훅은 돌지 않는다', async () => {
    await git('commit', '-qam', 'c', '--author', 't <t@example.com>');
    await PLACES[0]![1]();
    const copy = path.join(base, 'copy');
    const { store } = await CheckpointStore.clone(root, copy, { branch: 'b-studio/s1' });
    await writeFile(path.join(copy, 'a.txt'), 'c\n');
    await expect(store.commit('요청: c')).resolves.toBeDefined();
    expect(await ran()).toEqual([]);
  });
});
