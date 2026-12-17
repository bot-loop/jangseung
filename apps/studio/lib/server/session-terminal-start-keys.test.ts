import type { AgentTerminal, HostForeground, TerminalSize } from '@jangseung/sandbox';
import { beforeEach, describe, expect, it } from 'vitest';
import { terminalStatusOf } from './agents-overview';
import { closeSessionTerminal, hostTerminalForeground, noteSessionTerminalCli, openSessionTerminal, sessionTerminalPresence, writeStartScreenKeys, type TerminalBackend } from './session-terminal';
import { START_PENDING_MS, startKeysProblem } from './start-screen';

/**
 * CLI 시작 창(폴더 신뢰 등)에 스크립트가 키를 보내는 길(#1873). 여는 쪽(허용 목록)이라 "보낸다"보다 "모르면 보내지 않는다"를 더 많이 본다.
 * 진짜 셸·CLI 없이 가짜 터미널과 가짜 앞 프로세스(foreground)로만 본다
 */

class FakeTerminal implements AgentTerminal {
  written: string[] = [];
  #exit: Array<(code: number | null) => void> = [];
  constructor(readonly id: string) {}
  write(data: string) {
    this.written.push(data);
  }
  async resize(size: TerminalSize) {
    void size;
  }
  onData() {}
  onExit(listener: (code: number | null) => void) {
    this.#exit.push(listener);
  }
  close() {}
  exit(code: number | null) {
    for (const listener of this.#exit) listener(code);
  }
}

/** 첫 요청을 받는 가짜 백엔드. foreground를 주면 앞 프로세스를 그 값으로 답한다(주지 않으면 그 메서드가 없는 백엔드: 컨테이너처럼) */
function fakeBackend(foreground?: () => HostForeground) {
  const terminals: FakeTerminal[] = [];
  const backend: TerminalBackend = {
    async prepare(target) {
      return `${target.sandboxId}-place`;
    },
    open(_place, { id }) {
      const terminal = new FakeTerminal(id);
      terminals.push(terminal);
      return terminal;
    },
    acceptsInitialPrompt: true,
    async remove() {},
    async reachable() {
      return true;
    },
    unreachable: '닿지 못함',
    ...(foreground ? { foreground: () => foreground() } : {}),
  };
  return { backend, terminals };
}

const target = { sandboxId: 'studio-orders-start', root: '/work/orders', projectId: 'orders' };
const UP = '\x1b[A';
const DOWN = '\x1b[B';
const ENTER = '\r';
let counter = 0;
let id: string;

beforeEach(() => {
  id = `start-${++counter}`;
});

/** 첫 요청으로 연 터미널. 시작 창 판정의 시계는 연 시각에서 later만큼 지난 때로 둔다 */
async function opened(foreground: (() => HostForeground) | undefined, options: { initialPrompt?: string } = { initialPrompt: '주문 화면 고쳐 줘' }) {
  const { backend, terminals } = fakeBackend(foreground);
  await openSessionTerminal(id, target, {}, backend, options);
  const since = sessionTerminalPresence(id)?.startPendingSince ?? Date.now();
  const at = (later: number) => () => since + later;
  return { terminal: terminals[0]!, at, since };
}

const send = (keys: string[], now: () => number) => writeStartScreenKeys(id, keys, { gapMs: 0, now });

describe('시작 창에 보내는 키(#1873)', () => {
  it('시작 창(CLI가 시작 훅 없이 8초)이고 앞 프로세스가 우리 CLI면 옮기는 키와 답하는 키 하나를 보낸다', async () => {
    const { terminal, at } = await opened(() => 'cli');
    await expect(send([DOWN, ENTER], at(START_PENDING_MS))).resolves.toEqual({ sent: 2 });
    expect(terminal.written).toEqual([DOWN, ENTER]);
  });

  it('상태와 같은 판정을 쓴다: 상태가 시작 창을 알리기 전(8초 전)에는 보내지 않고, 알리는 순간부터 보낸다', async () => {
    const { terminal, at, since } = await opened(() => 'cli');
    const presence = sessionTerminalPresence(id)!;
    expect(terminalStatusOf(presence, undefined, since + START_PENDING_MS - 1).waiting).toBeUndefined();
    await expect(send([DOWN], at(START_PENDING_MS - 1))).rejects.toMatchObject({ status: 409 });
    expect(terminal.written).toEqual([]);
    expect(terminalStatusOf(presence, undefined, since + START_PENDING_MS)).toMatchObject({ cli: 'down', waiting: 'input' });
    await send([DOWN], at(START_PENDING_MS));
    expect(terminal.written).toEqual([DOWN]);
  });

  it('글자·붙여넣기·Ctrl 키는 받지 않는다(셸에 들어가면 명령이 된다). 아무것도 쓰지 않는다', async () => {
    const { terminal, at } = await opened(() => 'cli');
    for (const keys of [['r', 'm', ENTER], ['\x1b[200~ls\x1b[201~'], ['ls\r'], ['\x03'], ['\x04'], ['y'], ['0'], [' '], ['\x7f'], ['\x1b[H']]) {
      await expect(send(keys, at(START_PENDING_MS))).rejects.toMatchObject({ status: 400 });
    }
    expect(terminal.written).toEqual([]);
  });

  it('답하는 키는 맨 끝에 하나만: 답한 뒤 CLI가 끝나 셸로 떨어지면 뒤의 키가 셸에 쌓인다(위 → Enter는 지난 명령을 다시 실행한다)', async () => {
    expect(startKeysProblem([ENTER, UP, ENTER])).toBeDefined();
    expect(startKeysProblem(['2', UP])).toBeDefined();
    expect(startKeysProblem(['\x1b', ENTER])).toBeDefined();
    expect(startKeysProblem([UP, UP, DOWN, '1'])).toBeUndefined();
    const { terminal, at } = await opened(() => 'cli');
    await expect(send([ENTER, UP, ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 400 });
    expect(terminal.written).toEqual([]);
  });

  it('이 시작 창에 답한 뒤에는 다음 묶음을 보내지 않는다(CLI가 끝나는 동안 셸에 쌓이지 않게). 새로 연 터미널에서는 다시 받는다', async () => {
    const { terminal, at } = await opened(() => 'cli');
    await send([DOWN, ENTER], at(START_PENDING_MS));
    await expect(send([UP], at(START_PENDING_MS + 1_000))).rejects.toMatchObject({ status: 409, message: expect.stringContaining('이미 답하는 키') });
    await expect(send([ENTER], at(START_PENDING_MS + 1_000))).rejects.toMatchObject({ status: 409 });
    expect(terminal.written).toEqual([DOWN, ENTER]);

    closeSessionTerminal(id);
    const again = await opened(() => 'cli');
    await send([ENTER], again.at(START_PENDING_MS));
    expect(again.terminal.written).toEqual([ENTER]);
  });

  it('앞 프로세스가 셸이면 보내지 않고, 상태도 시작 창이 아니라 CLI가 떠 있지 않다고 알린다(CLI가 시작 창에서 끝나면 시작 훅이 오지 않는다)', async () => {
    const { terminal, at, since } = await opened(() => 'shell');
    expect(terminalStatusOf(sessionTerminalPresence(id)!, undefined, since + START_PENDING_MS)).toEqual({ cli: 'down' });
    await expect(send([UP], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409, message: expect.stringContaining('셸') });
    await expect(send([ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409 });
    expect(terminal.written).toEqual([]);
  });

  it('앞 프로세스를 모르면(읽지 못함, 다른 프로그램, 그 메서드가 없는 백엔드) 보내지 않는다', async () => {
    for (const foreground of [() => 'unknown' as const, () => 'other' as const, undefined]) {
      id = `start-${++counter}`;
      const { terminal, at } = await opened(foreground);
      await expect(send([DOWN, ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409 });
      expect(terminal.written).toEqual([]);
    }
  });

  it('키마다 다시 본다: 앞 프로세스가 셸로 바뀌면 그 뒤의 키는 보내지 않고 몇 개를 보냈는지 알린다', async () => {
    let current: HostForeground = 'cli';
    const { terminal, at } = await opened(() => current);
    const original = terminal.write.bind(terminal);
    terminal.write = (data: string) => {
      original(data);
      current = 'shell';
    };
    await expect(send([DOWN, UP, ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409, message: expect.stringContaining('앞의 키 1개는 보냈습니다') });
    expect(terminal.written).toEqual([DOWN]);
  });

  it('CLI가 떠 있으면(시작 훅이 왔다) 이 길로는 보내지 않는다. 보통 상태의 키는 터미널 입력으로 간다', async () => {
    const { terminal, at } = await opened(() => 'cli');
    noteSessionTerminalCli(id, true);
    await expect(send([ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409, message: expect.stringContaining('CLI가 떠 있습니다') });
    expect(terminal.written).toEqual([]);
  });

  it('첫 요청 없이 연 터미널(시작 창을 기다리지 않음), 열리지 않은 터미널에는 보내지 않는다', async () => {
    const { terminal, at } = await opened(() => 'cli', {});
    await expect(send([ENTER], at(START_PENDING_MS * 10))).rejects.toMatchObject({ status: 409 });
    expect(terminal.written).toEqual([]);
    await expect(writeStartScreenKeys('없는-세션', [ENTER], { gapMs: 0 })).rejects.toMatchObject({ status: 409 });
  });

  it('터미널이 끝나면 앞 프로세스를 묻지 않는다(끝난 터미널의 그룹 번호는 다른 프로세스의 것일 수 있다)', async () => {
    let asked = 0;
    const { terminal, at } = await opened(() => {
      asked += 1;
      return 'cli';
    });
    terminal.exit(0);
    await expect(send([ENTER], at(START_PENDING_MS))).rejects.toMatchObject({ status: 409 });
    expect(asked).toBe(0);
    expect(terminal.written).toEqual([]);
  });
});

describe('이 컴퓨터 방식의 앞 프로세스(hostTerminalForeground)', () => {
  const claude = { kind: 'claude' as const, cliPath: '/usr/local/bin/claude', nodePath: '/usr/local/bin/node' };
  const place = '/g';
  const hooked = ['/usr/local/bin/claude', '--mcp-config', '/g/mcp.json', '--settings', '/g/settings.json', '요청'];
  const terminalWith = (pid: number | undefined, group: number | undefined, shellJobControl = true) => Object.assign(new FakeTerminal('main'), { pid, foregroundPgid: () => group, shellJobControl });

  it('관문의 settings.json으로 붙은 claude가 앞에 있으면 cli, 셸이 앞이면 shell', () => {
    expect(hostTerminalForeground(place, claude, terminalWith(100, 200), (pid) => (pid === 200 ? hooked : null))).toBe('cli');
    expect(hostTerminalForeground(place, claude, terminalWith(100, 100), () => hooked)).toBe('shell');
  });

  it('작업 제어 없이 띄운 셸(bash·fish 등)에서는 셸이 앞이어도 모름이다: CLI가 떠 있어도 셸 그룹에서 돈다(#1873)', () => {
    expect(hostTerminalForeground(place, claude, terminalWith(100, 100, false), () => hooked)).toBe('unknown');
    expect(hostTerminalForeground(place, claude, Object.assign(new FakeTerminal('main'), { pid: 100, foregroundPgid: () => 100 }), () => hooked)).toBe('unknown');
  });

  it('claude가 아닌 CLI·자체 CLI·관문 없이 연 터미널·기억한 관문이 없으면 모름(앞에 붙은 claude가 있어도)', () => {
    const readArgv = () => hooked;
    for (const kind of ['codex', 'commandcode', 'gemini', 'opencode'] as const) {
      expect(hostTerminalForeground(place, { ...claude, kind }, terminalWith(100, 200), readArgv), kind).toBe('unknown');
    }
    expect(hostTerminalForeground(place, { ...claude, selfAgent: { loader: '/l', entry: '/e', model: 'm' } as never }, terminalWith(100, 200), readArgv)).toBe('unknown');
    expect(hostTerminalForeground('', claude, terminalWith(100, 200), readArgv)).toBe('unknown');
    expect(hostTerminalForeground(place, undefined, terminalWith(100, 200), readArgv)).toBe('unknown');
  });

  it('pid나 앞 그룹을 주지 않는 터미널(컨테이너 방식의 터미널 꼴)은 모름', () => {
    expect(hostTerminalForeground(place, claude, new FakeTerminal('main'), () => hooked)).toBe('unknown');
  });
});
