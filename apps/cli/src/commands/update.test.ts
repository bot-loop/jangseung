import { chmod, mkdir, mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { UpdateResult } from '../update-check';
import { brewUpgradeArgs, CHECK_EXIT, findInPath, KNOWN_TAPS, readInstalledTap, runUpdate, type UpdateDeps, type UpdateOptions } from './update';

const NEWER: UpdateResult = { status: 'newer', current: '0.1.0', latest: '0.2.0', fromCache: false };
const CURRENT: UpdateResult = { status: 'current', current: '0.2.0', latest: '0.2.0', fromCache: false };
const UNKNOWN: UpdateResult = { status: 'unknown', current: '0.1.0', reason: '네트워크 오류(x)' };

function harness(over: Partial<UpdateDeps> & { result?: UpdateResult } = {}) {
  const out: string[] = [];
  const err: string[] = [];
  const calls: string[] = [];
  const brewRuns: Array<{ brew: string; args: readonly string[] }> = [];
  const { result, ...rest } = over;
  const deps: UpdateDeps = {
    installed: true,
    check: async () => {
      calls.push('check');
      return result ?? NEWER;
    },
    findBrew: () => '/opt/homebrew/bin/brew',
    installedTap: () => 'dj258255/jangseung',
    isStudioRunning: () => false,
    stopStudio: async () => {
      calls.push('stop');
      return 0;
    },
    runBrew: async (brew, args) => {
      calls.push('brew');
      brewRuns.push({ brew, args });
      return 0;
    },
    out: (line) => out.push(line),
    err: (line) => err.push(line),
    ...rest,
  };
  return { deps, out, err, calls, brewRuns };
}
const opts = (over: Partial<UpdateOptions> = {}): UpdateOptions => ({ check: false, yes: false, json: false, ...over });

describe('jangseung update --check', () => {
  it('새 판 있음 10 · 최신 0 · 확인 못 함 11, 개발 모드에서도 확인한다', async () => {
    for (const [result, code, text] of [
      [NEWER, CHECK_EXIT.newer, '새 판 0.2.0이 있습니다'],
      [CURRENT, CHECK_EXIT.current, '최신입니다'],
      [UNKNOWN, CHECK_EXIT.unknown, '확인하지 못했습니다: 네트워크 오류(x)'],
    ] as const) {
      const h = harness({ result, installed: false });
      expect(await runUpdate(opts({ check: true }), h.deps)).toBe(code);
      expect(h.out.join('\n')).toContain(text);
      expect(h.calls).toEqual(['check']);
    }
    expect([CHECK_EXIT.current, CHECK_EXIT.newer, CHECK_EXIT.unknown]).toEqual([0, 10, 11]);
  });

  it('--json은 한 줄 JSON이다', async () => {
    const h = harness({ result: NEWER });
    await runUpdate(opts({ check: true, json: true }), h.deps);
    expect(h.out).toEqual([JSON.stringify({ status: 'newer', current: '0.1.0', latest: '0.2.0' })]);
    const u = harness({ result: UNKNOWN });
    await runUpdate(opts({ check: true, json: true }), u.deps);
    expect(JSON.parse(u.out[0]!)).toEqual({ status: 'unknown', current: '0.1.0', reason: '네트워크 오류(x)' });
  });
});

describe('jangseung update', () => {
  it('저장소(개발 모드)에서는 brew도 확인도 부르지 않고 안내만 한다', async () => {
    const h = harness({ installed: false });
    expect(await runUpdate(opts(), h.deps)).toBe(2);
    expect(h.calls).toEqual([]);
    expect(h.err.join('\n')).toMatch(/git pull 뒤 pnpm install/);
  });

  it('설치본이고 새 판이 있으면 brew upgrade --cask jangseung을 인자 배열로 부른다', async () => {
    const h = harness();
    expect(await runUpdate(opts(), h.deps)).toBe(0);
    expect(h.brewRuns).toEqual([{ brew: '/opt/homebrew/bin/brew', args: ['upgrade', '--cask', 'dj258255/jangseung/jangseung'] }]);
    expect(brewUpgradeArgs('dj258255/jangseung')).toEqual(['upgrade', '--cask', 'dj258255/jangseung/jangseung']);
    expect(h.calls).toEqual(['check', 'brew']);
  });

  it('bot-loop tap에서 설치했으면 그 tap의 이름으로 올린다(#1964)', async () => {
    const h = harness({ installedTap: () => 'bot-loop/jangseung' });
    expect(await runUpdate(opts(), h.deps)).toBe(0);
    expect(h.brewRuns).toEqual([{ brew: '/opt/homebrew/bin/brew', args: ['upgrade', '--cask', 'bot-loop/jangseung/jangseung'] }]);
    expect(KNOWN_TAPS).toEqual(['bot-loop/jangseung', 'dj258255/jangseung']);
  });

  it.each([
    ['기록 없음', undefined],
    ['모르는 tap', 'someone/jangseung'],
    ['공식 저장소', 'homebrew/cask'],
    ['대소문자만 다름', 'Bot-Loop/jangseung'],
  ])('설치한 tap을 모르면(%s) 스튜디오를 멈추지도 brew를 부르지도 않고 두 명령을 안내한다(#1964)', async (_name, tap) => {
    const h = harness({ installedTap: () => tap, isStudioRunning: () => true });
    expect(await runUpdate(opts({ yes: true }), h.deps)).toBe(1);
    expect(h.calls).toEqual(['check']);
    const text = h.err.join('\n');
    expect(text).toContain('brew upgrade --cask bot-loop/jangseung/jangseung');
    expect(text).toContain('brew upgrade --cask dj258255/jangseung/jangseung');
  });

  it('이미 최신이면 아무것도 멈추지도 올리지도 않는다', async () => {
    const h = harness({ result: CURRENT, isStudioRunning: () => true });
    expect(await runUpdate(opts(), h.deps)).toBe(0);
    expect(h.calls).toEqual(['check']);
  });

  it('확인을 못 했어도 brew가 판단하게 두고 올린다', async () => {
    const h = harness({ result: UNKNOWN });
    expect(await runUpdate(opts(), h.deps)).toBe(0);
    expect(h.out.join('\n')).toContain('확인하지 못했습니다');
    expect(h.calls).toEqual(['check', 'brew']);
  });

  it('brew가 PATH에 없으면 멈추지도 올리지도 않고 안내한다', async () => {
    const h = harness({ findBrew: () => undefined, isStudioRunning: () => true });
    expect(await runUpdate(opts({ yes: true }), h.deps)).toBe(1);
    expect(h.calls).toEqual(['check']);
    expect(h.err.join('\n')).toContain('brew를 찾지 못했습니다');
  });

  it('스튜디오가 떠 있으면 묻고, 승낙하면 멈춘 뒤 올린다(순서: stop → brew)', async () => {
    const asked: string[] = [];
    const h = harness({ isStudioRunning: () => true, ask: async (q) => (asked.push(q), true) });
    expect(await runUpdate(opts(), h.deps)).toBe(0);
    expect(asked).toHaveLength(1);
    expect(h.calls).toEqual(['check', 'stop', 'brew']);
    expect(h.err.join('\n')).toContain('먼저 멈춰야 합니다');
  });

  it('거절하면 아무것도 바꾸지 않는다', async () => {
    const h = harness({ isStudioRunning: () => true, ask: async () => false });
    expect(await runUpdate(opts(), h.deps)).toBe(1);
    expect(h.calls).toEqual(['check']);
  });

  it('물을 수 없는 환경(터미널 아님)에서는 --yes 없이 멈추지 않는다', async () => {
    const h = harness({ isStudioRunning: () => true });
    expect(await runUpdate(opts(), h.deps)).toBe(1);
    expect(h.calls).toEqual(['check']);
    expect(h.err.join('\n')).toContain('--yes');
  });

  it('--yes는 묻지 않고 멈춘 뒤 올린다', async () => {
    const h = harness({ isStudioRunning: () => true, ask: async () => { throw new Error('묻지 않아야 함'); } });
    expect(await runUpdate(opts({ yes: true }), h.deps)).toBe(0);
    expect(h.calls).toEqual(['check', 'stop', 'brew']);
  });

  it('스튜디오를 멈추지 못하면 올리지 않는다', async () => {
    const h = harness({ isStudioRunning: () => true, stopStudio: async () => 1 });
    expect(await runUpdate(opts({ yes: true }), h.deps)).toBe(1);
    expect(h.calls).toEqual(['check']);
  });

  it('brew가 실패하면 종료 코드 1로 알린다', async () => {
    const h = harness({ runBrew: async () => 7 });
    expect(await runUpdate(opts(), h.deps)).toBe(1);
    expect(h.err.join('\n')).toContain('종료 코드 7');
  });

  it('스튜디오가 안 떠 있으면 묻지 않는다', async () => {
    const h = harness({ ask: async () => { throw new Error('묻지 않아야 함'); } });
    expect(await runUpdate(opts(), h.deps)).toBe(0);
  });
});

describe('findInPath', () => {
  let dir: string;
  beforeEach(async () => {
    dir = await mkdtemp(path.join(tmpdir(), 'find-brew-'));
  });
  afterEach(async () => {
    await rm(dir, { recursive: true, force: true });
  });

  it('PATH의 절대 경로 폴더에서 실행 가능한 파일만 찾는다', async () => {
    const bin = path.join(dir, 'bin');
    const other = path.join(dir, 'other');
    await import('node:fs/promises').then((fs) => Promise.all([fs.mkdir(bin), fs.mkdir(other)]));
    await writeFile(path.join(other, 'brew'), '#!/bin/sh\n');
    await chmod(path.join(other, 'brew'), 0o644);
    await writeFile(path.join(bin, 'brew'), '#!/bin/sh\n');
    await chmod(path.join(bin, 'brew'), 0o755);
    expect(findInPath('brew', `${other}:${bin}`)).toBe(path.join(bin, 'brew'));
    expect(findInPath('brew', other)).toBeUndefined();
    expect(findInPath('brew', undefined)).toBeUndefined();
    // 상대 경로 항목은 건너뛴다(작업 폴더의 brew를 부르지 않는다)
    expect(findInPath('brew', 'bin:.')).toBeUndefined();
  });
});

describe('readInstalledTap: Homebrew 설치 기록의 tap 이름(#1964)', () => {
  let root: string;
  let appRoot: string;
  let receipt: string;
  beforeEach(async () => {
    root = await mkdtemp(path.join(tmpdir(), 'jangseung-tap-'));
    // 실제 설치본 모양(2026-12-23 v0.5.0): <Caskroom>/jangseung/<판>/jangseung/app, 기록은 <Caskroom>/jangseung/.metadata/INSTALL_RECEIPT.json
    appRoot = path.join(root, 'Caskroom', 'jangseung', '0.5.0', 'jangseung', 'app');
    await mkdir(appRoot, { recursive: true });
    await mkdir(path.join(root, 'Caskroom', 'jangseung', '.metadata'), { recursive: true });
    receipt = path.join(root, 'Caskroom', 'jangseung', '.metadata', 'INSTALL_RECEIPT.json');
  });
  afterEach(async () => {
    await rm(root, { recursive: true, force: true });
  });

  it('기록의 source.tap을 돌려준다', async () => {
    await writeFile(receipt, JSON.stringify({ source: { tap: 'dj258255/jangseung', version: '0.5.0' } }));
    expect(readInstalledTap(appRoot)).toBe('dj258255/jangseung');
  });

  it('기록이 없거나 깨졌거나 tap이 글자가 아니면 undefined', async () => {
    expect(readInstalledTap(appRoot)).toBeUndefined();
    await writeFile(receipt, '{');
    expect(readInstalledTap(appRoot)).toBeUndefined();
    await writeFile(receipt, JSON.stringify({ source: { tap: 1 } }));
    expect(readInstalledTap(appRoot)).toBeUndefined();
    await writeFile(receipt, JSON.stringify(null));
    expect(readInstalledTap(appRoot)).toBeUndefined();
  });

  it('기록이 링크면 따라가지 않는다', async () => {
    const elsewhere = path.join(root, 'other.json');
    await writeFile(elsewhere, JSON.stringify({ source: { tap: 'bot-loop/jangseung' } }));
    await symlink(elsewhere, receipt);
    expect(readInstalledTap(appRoot)).toBeUndefined();
  });

  it('너무 큰 기록은 읽지 않는다', async () => {
    await writeFile(receipt, JSON.stringify({ source: { tap: 'bot-loop/jangseung' }, pad: 'x'.repeat(2 * 1024 * 1024) }));
    expect(readInstalledTap(appRoot)).toBeUndefined();
  });

  it('Caskroom/jangseung 아래가 아니면(저장소 체크아웃 등) undefined', async () => {
    const other = path.join(root, 'src', 'a', 'b', 'app');
    await mkdir(other, { recursive: true });
    await mkdir(path.join(root, 'src', '.metadata'), { recursive: true });
    await writeFile(path.join(root, 'src', '.metadata', 'INSTALL_RECEIPT.json'), JSON.stringify({ source: { tap: 'bot-loop/jangseung' } }));
    expect(readInstalledTap(other)).toBeUndefined();
  });
});
