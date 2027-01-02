import { execFile } from 'node:child_process';
import { chmod, mkdir, mkdtemp, readdir, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CheckpointStore } from './checkpoints';

/** 작업 복사본의 설정만으로 프로그램이 도는 자리: 변경을 읽을 때의 필터와, 원격을 가져올 때의 `core.alternateRefsCommand`. 실제 git과 임시 저장소로 본다 */

vi.setConfig({ testTimeout: 60_000 });

const execFileAsync = promisify(execFile);
const saved = { global: process.env.GIT_CONFIG_GLOBAL, nosystem: process.env.GIT_CONFIG_NOSYSTEM };
let base: string;
let root: string;
let marks: string;
let globalConfig: string;

async function gitIn(dir: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', dir, '-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args]);
  return stdout.trim();
}
const git = (...args: string[]) => gitIn(root, ...args);
const leaveMark = (name: string) => `touch '${path.join(marks, name)}'; cat`;
const messageOf = (work: Promise<unknown>) => work.then(() => '통과', (error: Error) => error.message);

beforeEach(async () => {
  base = await realpath(await mkdtemp(path.join(tmpdir(), 'checkpoint-config-programs-')));
  root = path.join(base, 'work');
  marks = path.join(base, 'marks');
  globalConfig = path.join(base, 'global.gitconfig');
  await mkdir(root);
  await mkdir(marks);
  await writeFile(globalConfig, '');
  process.env.GIT_CONFIG_GLOBAL = globalConfig;
  process.env.GIT_CONFIG_NOSYSTEM = '1';
});

afterEach(async () => {
  for (const [key, value] of [['GIT_CONFIG_GLOBAL', saved.global], ['GIT_CONFIG_NOSYSTEM', saved.nosystem]] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  await rm(base, { recursive: true, force: true });
});

/** 필터를 쓰는 파일 하나가 바뀐 세션 */
async function filteredSession(options?: ConstructorParameters<typeof CheckpointStore>[1]): Promise<CheckpointStore> {
  await writeFile(path.join(root, '.gitattributes'), 'a.txt filter=x\n');
  await writeFile(path.join(root, 'a.txt'), 'a\n');
  const store = new CheckpointStore(root, options);
  await store.init();
  // 크기가 같아야 status도 내용을 필터로 다시 읽는다
  await writeFile(path.join(root, 'a.txt'), 'b\n');
  return store;
}

const READS: Array<[string, (store: CheckpointStore) => Promise<unknown>]> = [
  ['pendingFiles', (store) => store.pendingFiles()],
  ['pendingChanges', (store) => store.pendingChanges()],
  ['pendingPatch', (store) => store.pendingPatch('a.txt')],
  ['pendingFingerprint', (store) => store.pendingFingerprint()],
];

describe('변경 읽기와 저장소 설정의 필터', () => {
  it.each(READS)('%s: 작업 복사본 설정의 필터를 돌리지 않고 거부한다', async (_name, read) => {
    const store = await filteredSession();
    await git('config', 'filter.x.clean', leaveMark('clean'));
    await expect(read(store)).rejects.toThrow(/filter\.x\.clean/);
    expect(await readdir(marks)).toEqual([]);
  });

  it.each(READS)('%s: 저장소 설정을 읽지 못하면 status·diff를 부르지 않고 거부한다', async (_name, read) => {
    await filteredSession();
    const bin = path.join(base, 'git-spy.sh');
    await writeFile(bin, `#!/bin/sh\ncase " $* " in *" config --list "*) echo "fatal: bad config" >&2; exit 1;; *" status "*|*" diff "*) touch '${marks}/read';; esac\nexec git "$@"\n`);
    await chmod(bin, 0o755);
    await expect(read(new CheckpointStore(root, { gitBin: bin }))).rejects.toThrow(/git config 실패/);
    expect(await readdir(marks)).toEqual([]);
  });

  it('Rust가 부르는 커밋과 같은 글로 거부한다', async () => {
    const store = await filteredSession();
    await git('config', 'filter.x.clean', 'cat');
    const expected = await messageOf(store.commit('요청: b'));
    expect(expected).toContain('저장소 설정에 filter.x.clean이(가) 있습니다');
    for (const [name, read] of READS) expect(await messageOf(read(store)), name).toBe(expected);
  });

  it('사용자의 전역 설정에 있는 필터(git lfs install)와 필터가 아닌 저장소 설정은 막지 않는다', async () => {
    const store = await filteredSession();
    await writeFile(globalConfig, '[filter "x"]\n\tclean = cat\n\tsmudge = cat\n\trequired = true\n');
    await git('config', 'lfs.repositoryformatversion', '0');
    await git('config', 'lfs.https://example.com/a.git/info/lfs.access', 'basic');
    expect(await store.pendingFiles()).toEqual(['a.txt']);
    expect(await store.pendingChanges()).toEqual([{ file: 'a.txt', change: 'modified' }]);
    expect(await store.pendingPatch('a.txt')).toContain('+b');
  });

  it('내 폴더 방식은 사용자 저장소의 설정(git lfs install --local)과 관계없이 읽는다', async () => {
    await git('init', '-q');
    await git('config', 'filter.x.clean', leaveMark('clean'));
    const store = await filteredSession({ gitDir: path.join(base, 'state', '.git') });
    expect(await store.pendingFiles()).toEqual(['a.txt']);
    expect(await store.pendingPatch('a.txt')).toContain('+b');
    expect(await readdir(marks)).toEqual([]);
  });
});

describe('가져오기와 core.alternateRefsCommand', () => {
  it('작업 복사본 설정에 있으면 돌리지 않고 원격에 닿기 전에 멈춘다', async () => {
    const remote = path.join(base, 'remote.git');
    await execFileAsync('git', ['init', '-q', '--bare', '-b', 'main', remote]);
    await git('init', '-q', '-b', 'main');
    await writeFile(path.join(root, 'a.txt'), 'a\n');
    await git('add', '-A');
    await git('commit', '-qm', 'a');
    await git('remote', 'add', 'origin', remote);
    await git('push', '-q', 'origin', 'main');
    const copy = path.join(base, 'copy');
    const { store, start } = await CheckpointStore.clone(root, copy, { branch: 'b-studio/s1' });
    const remembered = { branch: 'b-studio/s1', lastCheckpoint: start.sha, originUrl: remote };
    // 다른 저장소의 객체를 빌려 쓰면 가져올 때 그 저장소의 ref를 이 명령으로 묻는다
    await writeFile(path.join(copy, '.git/objects/info/alternates'), `${path.join(remote, 'objects')}\n`);
    await gitIn(copy, 'config', 'core.alternateRefsCommand', `touch '${path.join(marks, 'refs')}' #`);
    const message = await messageOf(store.baseStatus(remembered, { force: true }));
    expect(await readdir(marks)).toEqual([]);
    expect(message).toMatch(/core\.alternaterefscommand/i);
  });
});
