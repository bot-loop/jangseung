import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { StudioClient } from '../desk/client';
import { connectStudio } from './connect';
import { ctlMain } from './main';
import { EXIT } from './phase';
import { FAKE_TOKEN, FakeStudio } from './fake-studio';

let studio: FakeStudio;

beforeEach(async () => {
  studio = new FakeStudio();
  await studio.start();
});
afterEach(async () => {
  await studio.close();
});

const TIMING = { enterGapMs: 10, confirmPollMs: 40, confirmMs: 500, settleMs: 120, keyGapMs: 5, readSettleMs: 60, watch: { pollMs: 50, retryMs: 20 } };

/** 명령 하나를 돌려 종료 코드와 stdout·stderr 줄을 받는다 */
async function run(args: string[], extra: { env?: Record<string, string>; connectOnly?: boolean; signal?: AbortSignal; stdin?: Readable & { isTTY?: boolean } } = {}) {
  const out: string[] = [];
  const err: string[] = [];
  const code = await ctlMain(args, {
    env: extra.env ?? {},
    out: (line) => out.push(line),
    err: (line) => err.push(line),
    timing: TIMING,
    ...(extra.signal ? { signal: extra.signal } : {}),
    ...(extra.stdin ? { stdin: extra.stdin } : {}),
    connect: async () => new StudioClient({ origin: `http://127.0.0.1:${studio.port}`, token: FAKE_TOKEN }),
  });
  return { code, out, err };
}

describe('세션 하나를 처음부터 끝까지', () => {
  it('new → wait → read → status → ls → stop', async () => {
    const created = await run(['new', 'p1', '로그인 만들어 줘']);
    expect(created.code).toBe(EXIT.ok);
    // stdout에는 id 한 줄만(스크립트가 $(...)로 받는다)
    expect(created.out).toHaveLength(1);
    const id = created.out[0]!;
    expect(studio.startBodies[0]).toMatchObject({ projectId: 'p1', route: 'rules', request: '로그인 만들어 줘', terminal: true });

    const waited = await run(['wait', id, '--for', 'idle', '--timeout', '10', '--json']);
    expect(waited.code).toBe(EXIT.ok);
    expect(JSON.parse(waited.out[0]!)).toMatchObject({ ok: true, code: 0, session: id, phase: 'idle', gate: 'passed' });

    const text = await run(['read', id]);
    expect(text.code).toBe(EXIT.ok);
    expect(text.out.join('\n')).toContain('로그인 만들어 줘');
    expect(text.out.join('\n')).toContain('작업을 마쳤습니다');
    expect(text.out.join('\n')).not.toContain('\x1b');

    const tail = await run(['read', id, '--lines', '1', '--json']);
    expect(JSON.parse(tail.out[0]!)).toMatchObject({ session: id, cols: 80, rows: 10, lines: ['작업을 마쳤습니다'] });

    const st = await run(['status', id, '--json']);
    const parsed = JSON.parse(st.out[0]!);
    expect(parsed).toMatchObject({ id, phase: 'idle', gate: 'passed', gateDetail: { state: 'passed', checkpoints: 1 } });
    expect(parsed.checkpoints[0]).toMatchObject({ shortSha: 'abc1234', message: '로그인 추가', files: ['src/a.ts'] });
    expect(parsed.changedFiles).toEqual([{ file: 'src/b.ts', change: 'modified', added: 3, removed: 1 }]);
    expect(parsed.needsAttention).toEqual([]);
    expect((await run(['status', id])).out.join('\n')).toContain('바뀐 파일 1개');

    const listed = await run(['ls', '--json']);
    expect(JSON.parse(listed.out[0]!)).toEqual([expect.objectContaining({ id, project: 'demo', phase: 'idle', gate: 'passed' })]);
    expect((await run(['ls', '--project', 'p1'])).out[0]).toContain(id);
    expect((await run(['ls', '--project', 'other'])).out).toEqual([]);

    const stopped = await run(['stop', '--session', id.slice(0, 3)]);
    expect(stopped.code).toBe(EXIT.ok);
    expect(studio.calls).toContain('DELETE /api/sessions/' + id);
    expect((await run(['wait', id, '--for', 'done', '--timeout', '5'])).code).toBe(EXIT.ok);
  });

  it('wait: 사람이 끊은 듯한 추정(ADR-304)은 done으로 성공하지 않고, idle·any는 inferred를 싣고 끝난다', async () => {
    const session = studio.addSession({ state: 'working', workingSince: new Date().toISOString(), terminal: { cli: 'up', inferred: 'interrupted' } });
    const id = session.item.id;
    // done은 끝남의 증거가 있어야 한다: 추정만으로는 시간 초과다
    const done = await run(['wait', id, '--for', 'done', '--timeout', '1', '--json']);
    expect(done.code).toBe(EXIT.timeout);
    expect(JSON.parse(done.out[0]!)).toMatchObject({ ok: false, phase: 'interrupted' });
    expect(JSON.parse(done.out[0]!).inferred).toBeUndefined();
    const idle = await run(['wait', id, '--for', 'idle', '--timeout', '5', '--json']);
    expect(idle.code).toBe(EXIT.ok);
    expect(JSON.parse(idle.out[0]!)).toMatchObject({ ok: true, phase: 'interrupted', inferred: true });
    expect(JSON.parse((await run(['status', id, '--json'])).out[0]!)).toMatchObject({ phase: 'interrupted', inferred: true });
    expect((await run(['wait', id, '--for', 'any', '--timeout', '5'])).out.join('\n')).toContain('끊긴 듯함(추정)');
  });

  it('status: 사용 한도를 기다리면 언제까지인지 보이고, wait는 끝난 것으로 보지 않는다(ADR-385)', async () => {
    const limitWait = { since: '2027-01-02T00:00:00.000Z', until: '2027-01-02T06:00:00.000Z' };
    const session = studio.addSession({ state: 'working', workingSince: new Date().toISOString(), terminal: { cli: 'up', limitWait } });
    const id = session.item.id;
    expect(JSON.parse((await run(['status', id, '--json'])).out[0]!)).toMatchObject({ phase: 'working', limitWait });
    expect((await run(['status', id])).out.join('\n')).toContain('사용 한도에 걸려 CLI가 이어 가기를 기다립니다(늦어도 2027-01-02T06:00:00.000Z에 닫습니다)');
    expect((await run(['wait', id, '--for', 'done', '--timeout', '1'])).code).toBe(EXIT.timeout);
  });

  it('status: 권한을 물으면 하려는 일을 보이고, 지금 권한의 것이 아니거나 받지 못하면 한 줄만 보인다(ADR-386)', async () => {
    const at = '2027-01-02T00:00:00.000Z';
    const session = studio.addSession({ state: 'working', permissionAt: at, terminal: { cli: 'up', waiting: 'permission', message: 'Edit 허락 필요: a.ts' } });
    const id = session.item.id;
    const permission = { at, lines: ['- old', '+ n\u202eew\u001b[2J'], truncated: true as const };
    session.permission = permission;
    const shown = (await run(['status', id])).out.join('\n');
    expect(shown).toContain('    - old\n    + new\n    (… 더 있습니다)');
    expect(JSON.parse((await run(['status', id, '--json'])).out[0]!)).toMatchObject({ permission: { at, lines: ['- old', '+ new'], truncated: true } });
    session.permission = { ...permission, at: '2027-01-01T00:00:00.000Z' };
    expect((await run(['status', id])).out.join('\n')).not.toContain('old');
    session.permission = undefined;
    const plain = await run(['status', id]);
    expect(plain.code).toBe(EXIT.ok);
    expect(plain.out.join('\n')).toContain('permission: Edit 허락 필요: a.ts');
  });

  it('new: --backend·--account·--model은 직접 고름으로 보내고, 규칙일 때는 보내지 않는다', async () => {
    const direct = await run(['new', 'demo', '일', '--backend', 'codex', '--account', 'work', '--model', 'gpt-x']);
    expect(direct.code).toBe(EXIT.ok);
    expect(studio.startBodies[0]).toMatchObject({ route: 'direct', backend: 'codex', accountId: 'work', model: 'gpt-x' });
    const bad = await run(['new', 'p1', '일', '--model', 'x']);
    expect(bad.code).toBe(EXIT.usage);
    expect(studio.startBodies).toHaveLength(1);
  });

  it('new: 없는 프로젝트는 8', async () => {
    const result = await run(['new', 'nope', '일']);
    expect(result.code).toBe(EXIT.notFound);
    expect(result.err.join('\n')).toContain('찾을 수 없습니다');
    expect(studio.startBodies).toHaveLength(0);
  });
});

describe('send: Enter 확인', () => {
  it('글을 붙여넣기 표지로 보내고 Enter를 따로 보낸다. 받으면 0', async () => {
    const session = studio.addSession();
    const result = await run(['send', session.item.id, '테스트도 추가해 줘', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!)).toEqual({ ok: true, session: session.item.id, confirmed: true, retried: false });
    expect(session.inputs).toEqual(['\x1b[200~테스트도 추가해 줘\x1b[201~', '\r']);
    expect(session.requests).toEqual(['테스트도 추가해 줘']);
  });

  it('Enter가 먹지 않으면 한 번 더 보내고, 그래서 받으면 0', async () => {
    studio.options.dropEnters = 1;
    const session = studio.addSession();
    const result = await run(['send', session.item.id, '다시 해 줘', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ confirmed: true, retried: true });
    expect(session.inputs.filter((entry) => entry === '\r')).toHaveLength(2);
    expect(session.requests).toEqual(['다시 해 줘']);
  });

  it('두 번 다 먹지 않으면 9와 화면 끝 줄', async () => {
    studio.options.dropEnters = 2;
    const session = studio.addSession();
    const result = await run(['send', session.item.id, '안 들어가는 글']);
    expect(result.code).toBe(EXIT.unconfirmed);
    expect(result.err.join('\n')).toContain('확인');
    expect(result.err.join('\n')).toContain('[입력줄] 안 들어가는 글');
    expect(session.requests).toEqual([]);
    // Enter는 최초 한 번과 재시도 한 번뿐이다
    expect(session.inputs.filter((entry) => entry === '\r')).toHaveLength(2);
  });

  it('첫 Enter 뒤 세션이 권한 창으로 넘어가면(이미 작업 중이었어도) 반응으로 치고 Enter를 다시 보내지 않는다', async () => {
    studio.options.dropEnters = 1;
    const session = studio.addSession({ state: 'working', workingSince: '2026-11-30T00:00:00.000Z' });
    studio.options.onDroppedEnter = (target) => setTimeout(() => studio.touch(target.item.id, { terminal: { cli: 'up', waiting: 'permission' } }), 60);
    const result = await run(['send', session.item.id, '진행해', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ confirmed: true, retried: false });
    expect(session.inputs.filter((entry) => entry === '\r')).toHaveLength(1);
  });

  it('첫 Enter에 반응이 없고 그 뒤 CLI가 사라졌으면 Enter를 다시 보내지 않고 이유와 함께 끝낸다', async () => {
    studio.options.dropEnters = 1;
    const session = studio.addSession();
    studio.options.onDroppedEnter = (target) => setTimeout(() => studio.touch(target.item.id, { terminal: { cli: 'down' } }), 60);
    const result = await run(['send', session.item.id, '다시', '--json']);
    expect(result.code).toBe(EXIT.failed);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ ok: false, confirmed: false, retried: false });
    expect(result.out.join('\n')).toContain('다시 보내지 않았습니다');
    expect(session.inputs.filter((entry) => entry === '\r')).toHaveLength(1);
  });

  it('글 안의 붙여넣기 표지와 ESC는 지워서 보낸다(붙여넣기를 일찍 끝내거나 키가 되지 못하게)', async () => {
    const session = studio.addSession();
    await run(['send', session.item.id, 'a\x1b[201~b\x1b[Dc']);
    expect(session.inputs[0]).toBe('\x1b[200~ab[Dc\x1b[201~');
  });

  it('권한·질문·입력 창, CLI 없음, 끝난 세션에는 보내지 않는다(아무것도 입력하지 않는다)', async () => {
    const permission = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'permission' } });
    const question = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'question' } });
    const noCli = studio.addSession({ terminal: { cli: 'down' } });
    const done = studio.addSession({ state: 'stopped' });
    expect((await run(['send', permission.item.id, '네'])).code).toBe(EXIT.permission);
    expect((await run(['send', question.item.id, '네'])).code).toBe(EXIT.input);
    expect((await run(['send', noCli.item.id, '네'])).code).toBe(EXIT.failed);
    expect((await run(['send', done.item.id, '네'])).code).toBe(EXIT.ended);
    for (const session of [permission, question, noCli, done]) expect(session.inputs).toEqual([]);
  });

  it('빈 글은 2, 없는 세션은 8', async () => {
    const session = studio.addSession();
    expect((await run(['send', session.item.id, '  '])).code).toBe(EXIT.usage);
    expect((await run(['send', 'zzz', '글'])).code).toBe(EXIT.notFound);
  });
});

describe('send: --stdin·--from-file', () => {
  let dir: string;
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'send-input-'));
  });
  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  const piped = (text: string | Buffer) => Readable.from([Buffer.from(text)]) as Readable & { isTTY?: boolean };
  const SECRET = '비밀-토큰-9f3a\n둘째 줄';

  it('--stdin: 표준 입력을 끝까지 읽어 보낸다. 여러 줄도 그대로, 끝 줄바꿈 하나는 뗀다(Enter가 두 번 가지 않게)', async () => {
    const session = studio.addSession();
    const result = await run(['send', session.item.id, '--stdin', '--json'], { stdin: piped('첫 줄\n둘째 줄\n') });
    expect(result.code).toBe(EXIT.ok);
    expect(session.inputs).toEqual(['\x1b[200~첫 줄\n둘째 줄\x1b[201~', '\r']);
    expect(session.requests).toEqual(['첫 줄\n둘째 줄']);
  });

  it('--stdin: \\r\\n 하나도 떼고, 줄바꿈 둘이면 하나는 남긴다', async () => {
    const session = studio.addSession();
    await run(['send', session.item.id, '--stdin'], { stdin: piped('가\r\n') });
    expect(session.inputs[0]).toBe('\x1b[200~가\x1b[201~');
    const other = studio.addSession();
    await run(['send', other.item.id, '--stdin'], { stdin: piped('나\n\n') });
    expect(other.inputs[0]).toBe('\x1b[200~나\n\x1b[201~');
  });

  it('--from-file: 파일을 읽어 보낸다', async () => {
    const file = join(dir, 'msg.txt');
    writeFileSync(file, '파일에서 온 글\n');
    const session = studio.addSession();
    const result = await run(['send', session.item.id, '--from-file', file]);
    expect(result.code).toBe(EXIT.ok);
    expect(session.requests).toEqual(['파일에서 온 글']);
  });

  it('보낸 글 원문은 --json 출력에도 stderr에도 남지 않는다(성공)', async () => {
    const file = join(dir, 'm.txt');
    writeFileSync(file, SECRET);
    const a = studio.addSession();
    const viaStdin = await run(['send', a.item.id, '--stdin', '--json'], { stdin: piped(SECRET) });
    const b = studio.addSession();
    const viaFile = await run(['send', b.item.id, '--from-file', file, '--json']);
    for (const result of [viaStdin, viaFile]) {
      expect(result.code).toBe(EXIT.ok);
      const all = [...result.out, ...result.err].join('\n');
      expect(all).not.toContain('비밀-토큰');
      expect(all).not.toContain('둘째 줄');
    }
    expect(a.requests).toEqual([SECRET]);
  });

  it('CLI가 못 받아 9로 끝나도 화면 끝 줄(입력줄에 남은 글)을 싣지 않는다. 인자 글은 기존대로 싣는다', async () => {
    studio.options.dropEnters = 2;
    const session = studio.addSession();
    const viaStdin = await run(['send', session.item.id, '--stdin', '--json'], { stdin: piped(SECRET) });
    expect(viaStdin.code).toBe(EXIT.unconfirmed);
    expect(viaStdin.out.join('\n')).not.toContain('비밀-토큰');
    expect(viaStdin.err.join('\n')).not.toContain('비밀-토큰');
    expect(JSON.parse(viaStdin.out[0]!)).toMatchObject({ ok: false, confirmed: false, retried: true });

    studio.options.dropEnters = 2;
    const text = await run(['send', session.item.id, '--stdin'], { stdin: piped(SECRET) });
    expect(text.code).toBe(EXIT.unconfirmed);
    expect(text.err.join('\n')).not.toContain('비밀-토큰');

    studio.options.dropEnters = 2;
    const viaArg = await run(['send', session.item.id, '인자글']);
    expect(viaArg.err.join('\n')).toContain('[입력줄] 인자글');
  });

  it('인자 글·--stdin·--from-file은 하나만: 둘 이상이거나 하나도 없으면 2, 아무것도 보내지 않는다', async () => {
    const file = join(dir, 'a.txt');
    writeFileSync(file, '글');
    const session = studio.addSession();
    const id = session.item.id;
    expect((await run(['send', id, '글', '--stdin'], { stdin: piped('x') })).code).toBe(EXIT.usage);
    expect((await run(['send', id, '글', '--from-file', file])).code).toBe(EXIT.usage);
    expect((await run(['send', id, '--stdin', '--from-file', file], { stdin: piped('x') })).code).toBe(EXIT.usage);
    expect((await run(['send', id])).code).toBe(EXIT.usage);
    expect((await run(['wait', id, '--stdin'])).code).toBe(EXIT.usage);
    expect((await run(['read', id, '--from-file', file])).code).toBe(EXIT.usage);
    expect(session.inputs).toEqual([]);
    expect(studio.calls).toEqual([]);
  });

  it('빈 글(빈 입력·줄바꿈뿐·빈 파일)은 2이고 스튜디오에 붙지 않는다', async () => {
    const empty = join(dir, 'empty.txt');
    writeFileSync(empty, '');
    expect((await run(['send', 's', '--stdin'], { stdin: piped('') })).code).toBe(EXIT.usage);
    expect((await run(['send', 's', '--stdin'], { stdin: piped('\n') })).code).toBe(EXIT.usage);
    expect((await run(['send', 's', '--from-file', empty])).code).toBe(EXIT.usage);
    expect(studio.calls).toEqual([]);
  });

  it('표준 입력이 터미널이면 기다리지 않고 2로 끝난다', async () => {
    const tty = new Readable({ read() {} }) as Readable & { isTTY?: boolean }; // 아무것도 안 주고 끝나지도 않는다
    tty.isTTY = true;
    const result = await Promise.race([run(['send', 's', '--stdin'], { stdin: tty }), new Promise<never>((_, reject) => setTimeout(() => reject(new Error('표준 입력을 기다렸다')), 2000))]);
    expect(result.code).toBe(EXIT.usage);
    expect(result.err.join('\n')).toContain('터미널');
    tty.destroy();
  });

  it('상한을 넘으면 2. 파일은 읽기 전에 크기로, 표준 입력은 읽는 도중에 막는다', async () => {
    const { SEND_MAX_BYTES } = await import('./send-input');
    const session = studio.addSession();
    const fits = join(dir, 'fits.txt');
    writeFileSync(fits, 'a'.repeat(SEND_MAX_BYTES));
    // 상한 딱 그만큼은 서버로 나간다(큰 화면을 그리는 가짜 CLI의 확인 시간은 따지지 않는다)
    await run(['send', session.item.id, '--from-file', fits]);
    // (클라이언트가 64KiB씩 나눠 보내므로 이어 붙여 센다)
    expect(Buffer.byteLength(session.inputs.filter((entry) => entry !== '\r').join(''), 'utf8')).toBe(256 * 1024);
    const big = join(dir, 'big.txt');
    writeFileSync(big, 'a'.repeat(SEND_MAX_BYTES + 3));
    const bigResult = await run(['send', session.item.id, '--from-file', big]);
    expect(bigResult.code).toBe(EXIT.usage);
    expect(bigResult.err.join('\n')).toContain('너무 깁니다');
    // 상한을 넘은 파일은 서버로 가지 않았다(입력은 처음 보낸 것뿐)
    expect(session.inputs.filter((entry) => entry !== '\r').join('')).toHaveLength(256 * 1024);
    // 끝이 없는 표준 입력: 상한에서 끊는다(끝까지 읽으려 하면 시험이 멈춘다)
    let produced = 0;
    const endless = new Readable({
      read() {
        // 이벤트 루프를 막지 않게 한 덩이씩 비동기로 낸다(상한이 없는 변이에서도 시험이 멈추지 않고 실패한다)
        setImmediate(() => {
          produced += 65536;
          this.push(produced > 8 * 1024 * 1024 ? null : Buffer.alloc(65536, 0x61));
        });
      },
    }) as Readable & { isTTY?: boolean };
    const piped2 = await run(['send', session.item.id, '--stdin'], { stdin: endless });
    endless.destroy();
    expect(piped2.code).toBe(EXIT.usage);
    expect(produced).toBeLessThan(SEND_MAX_BYTES * 3);
  });

  it('정규 파일이 아니면(폴더·없는 경로·UTF-8 아님) 읽지 않고 2. 링크가 가리키는 정규 파일은 받는다', async () => {
    const folder = join(dir, 'folder');
    mkdirSync(folder);
    const bad = join(dir, 'bad.bin');
    writeFileSync(bad, Buffer.from([0xff, 0xfe, 0x41]));
    const real = join(dir, 'real.txt');
    writeFileSync(real, '링크 너머의 글');
    const link = join(dir, 'link.txt');
    symlinkSync(real, link);
    expect((await run(['send', 's', '--from-file', folder])).code).toBe(EXIT.usage);
    expect((await run(['send', 's', '--from-file', join(dir, 'none')])).code).toBe(EXIT.usage);
    expect((await run(['send', 's', '--from-file', bad])).code).toBe(EXIT.usage);
    expect(studio.calls).toEqual([]);
    const session = studio.addSession();
    expect((await run(['send', session.item.id, '--from-file', link])).code).toBe(EXIT.ok);
  });

  it('권한 창 등 보낼 수 없는 세션은 글을 읽은 뒤에도 보내지 않는다(기존 동작 그대로)', async () => {
    const permission = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'permission' } });
    expect((await run(['send', permission.item.id, '--stdin'], { stdin: piped('네') })).code).toBe(EXIT.permission);
    expect(permission.inputs).toEqual([]);
  });
});

describe('read', () => {
  it('--raw는 서식 제어 문자를 남긴 지금 화면, 기본은 서식 없는 글', async () => {
    const session = studio.addSession({}, '\x1b[31m빨간 글\x1b[0m\r\n둘째 줄\r\n');
    const raw = await run(['read', session.item.id, '--raw']);
    expect(raw.out[0]).toContain('\x1b[');
    expect(raw.out.join('\n')).toContain('빨간 글');
    const plain = await run(['read', session.item.id]);
    expect(plain.out).toEqual(['빨간 글', '둘째 줄']);
  });

  it('지난 줄까지 합쳐 마지막 N줄을 준다(화면 10줄을 넘는 출력)', async () => {
    const many = Array.from({ length: 25 }, (_, index) => `줄 ${index + 1}`).join('\r\n') + '\r\n';
    const session = studio.addSession({}, many);
    expect((await run(['read', session.item.id, '--lines', '3'])).out).toEqual(['줄 23', '줄 24', '줄 25']);
    // 기본은 지금 화면만(10줄 안)
    expect((await run(['read', session.item.id])).out.length).toBeLessThanOrEqual(10);
  });

  it('터미널이 닫혔으면 서버가 알린 까닭과 함께 1', async () => {
    const session = studio.addSession();
    session.closed = '이 세션은 만든 사람만 쓸 수 있습니다';
    const result = await run(['read', session.item.id]);
    expect(result.code).toBe(EXIT.failed);
    expect(result.err.join('\n')).toContain('만든 사람만');
  });
});

describe('keys', () => {
  it('권한 창에 키로 답한다: 숫자·Enter·Esc', async () => {
    const session = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'permission' } });
    const result = await run(['keys', session.item.id, '1', 'Enter']);
    expect(result.code).toBe(EXIT.ok);
    expect(session.inputs).toEqual(['1', '\r']);
    // 답했으니 권한 대기가 풀렸다
    expect((await run(['wait', session.item.id, '--for', 'idle', '--timeout', '5'])).code).toBe(EXIT.ok);
  });

  it('모르는 키 이름은 아무것도 보내지 않고 2', async () => {
    const session = studio.addSession();
    const result = await run(['keys', session.item.id, 'Down', 'Entr']);
    expect(result.code).toBe(EXIT.usage);
    expect(session.inputs).toEqual([]);
  });

  it('CLI가 없으면 셸에 들어가지 않게 보내지 않는다', async () => {
    const session = studio.addSession({ terminal: { cli: 'down' } });
    expect((await run(['keys', session.item.id, 'Enter'])).code).toBe(EXIT.failed);
    expect(session.inputs).toEqual([]);
    expect(studio.calls.some((call) => call.includes('/start-keys'))).toBe(false);
  });
});

describe('keys: CLI 시작 창(#1873)', () => {
  /** 스튜디오가 시작 창을 알린 세션(상태와 같은 꼴: CLI 없음 + 입력 필요) */
  const startScreen = () => studio.addSession({ state: 'idle', terminal: { cli: 'down', waiting: 'input', message: '그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요' } });
  const startKeysOf = (session: { startKeys?: string[][] }) => session.startKeys ?? [];
  const startCalls = () => studio.calls.filter((call) => call.includes('/start-keys'));

  it('상태가 시작 창을 알리면 keys를 스튜디오의 시작 창 길로 보낸다(셸로 가는 보통 입력은 쓰지 않는다)', async () => {
    const session = startScreen();
    const result = await run(['keys', session.item.id, 'Down', 'Enter', '--json']);
    expect(result.err).toEqual([]);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ ok: true, session: session.item.id, keys: ['Down', 'Enter'], startScreen: true });
    expect(startKeysOf(session)).toEqual([['\x1b[B', '\r']]);
    expect(session.inputs).toEqual([]);
  });

  it('시작 창이어도 글(send)은 보내지 않는다', async () => {
    const session = startScreen();
    const result = await run(['send', session.item.id, 'rm -rf build']);
    expect(result.code).toBe(EXIT.failed);
    expect(result.err.join('\n')).toContain('CLI가 떠 있지 않습니다');
    expect(session.inputs).toEqual([]);
    expect(startCalls()).toEqual([]);
  });

  it('스튜디오가 앞에 셸이 있다고 거절하면(시작 창에서 CLI가 끝났다) 그 까닭으로 실패하고 다른 길로 보내지 않는다', async () => {
    const session = startScreen();
    studio.options.startKeysRefusal = { status: 409, error: '터미널 앞에 셸이 있습니다(CLI가 끝났거나 셸이 CLI를 작업으로 띄우지 않았습니다). 키가 명령으로 실행될 수 있어 보내지 않습니다' };
    const result = await run(['keys', session.item.id, 'Up', 'Enter']);
    expect(result.code).toBe(EXIT.failed);
    expect(result.err.join('\n')).toContain('터미널 앞에 셸이 있습니다');
    expect(startCalls()).toHaveLength(1);
    expect(session.inputs).toEqual([]);
  });

  it('스튜디오가 앞 프로세스를 모른다고 거절하면 실패한다', async () => {
    const session = startScreen();
    studio.options.startKeysRefusal = { status: 409, error: '터미널 앞에 무엇이 떠 있는지 확인하지 못했습니다. 키가 셸에 들어갈 수 있어 보내지 않습니다' };
    const result = await run(['keys', session.item.id, 'Enter']);
    expect(result.code).toBe(EXIT.failed);
    expect(result.err.join('\n')).toContain('확인하지 못했습니다');
    expect(session.inputs).toEqual([]);
  });

  it('시작 창 길이 없는 스튜디오(옛 판·다른 엔진의 404·501)면 보통 입력으로 돌아가지 않고 실패한다', async () => {
    for (const status of [404, 501]) {
      const session = startScreen();
      studio.options.startKeysRefusal = { status, error: '없는 길' };
      const result = await run(['keys', session.item.id, 'Enter']);
      expect(result.code).toBe(EXIT.failed);
      expect(result.err.join('\n')).toContain('시작 창에 키를 보내는 길이 없습니다');
      expect(session.inputs).toEqual([]);
    }
  });

  it('스튜디오가 키 묶음을 거절하면(글자·답하는 키가 끝이 아님) 사용법 오류 2', async () => {
    const session = startScreen();
    studio.options.startKeysRefusal = { status: 400, error: '시작 창에는 방향키·Tab·Enter·Esc·숫자 1~9만 보냅니다' };
    const result = await run(['keys', session.item.id, 'y']);
    expect(result.code).toBe(EXIT.usage);
    expect(session.inputs).toEqual([]);
  });

  it('CLI가 떠 있는 보통 상태는 지금과 같다: 터미널 입력으로 보내고 시작 창 길은 쓰지 않는다', async () => {
    const session = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'permission' } });
    expect((await run(['keys', session.item.id, '1'])).code).toBe(EXIT.ok);
    expect(session.inputs).toEqual(['1']);
    expect(startCalls()).toEqual([]);
  });

  it('CLI가 없고 시작 창도 알리지 않은 세션(셸)은 스튜디오에 묻지 않고 지금처럼 거절한다', async () => {
    const session = studio.addSession({ terminal: { cli: 'down', waiting: 'idle' } });
    expect((await run(['keys', session.item.id, 'Enter'])).code).toBe(EXIT.failed);
    expect(session.inputs).toEqual([]);
    expect(startCalls()).toEqual([]);
  });
});

describe('wait', () => {
  it('시간 안에 조건이 안 되면 3', async () => {
    const session = studio.addSession({ state: 'working', workingSince: new Date().toISOString() });
    const result = await run(['wait', session.item.id, '--for', 'idle', '--timeout', '1', '--json']);
    expect(result.code).toBe(EXIT.timeout);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ ok: false, code: 3, phase: 'working' });
  });

  it('권한 대기가 되면 바로 4', async () => {
    const session = studio.addSession({ state: 'working' });
    setTimeout(() => studio.touch(session.item.id, { terminal: { cli: 'up', waiting: 'permission', message: 'Bash 실행' } }), 80);
    const result = await run(['wait', session.item.id, '--timeout', '5']);
    expect(result.code).toBe(EXIT.permission);
  });

  it('작업이 끝나도 게이트가 실패면 1, gate를 기다렸다면 같다', async () => {
    studio.options.gateResult = 'failed';
    const created = await run(['new', 'p1', '일']);
    const id = created.out[0]!;
    const result = await run(['wait', id, '--for', 'gate', '--timeout', '10', '--json']);
    expect(result.code).toBe(EXIT.failed);
    expect(JSON.parse(result.out[0]!).reason).toContain('테스트 2개 실패');
  });

  it('검증 중인 사이에는 쉬는 것으로 치지 않는다: idle은 게이트가 끝난 뒤에 나온다', async () => {
    studio.options.gateMs = 400;
    const created = await run(['new', 'p1', '일']);
    const started = Date.now();
    const result = await run(['wait', created.out[0]!, '--for', 'idle', '--timeout', '10', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!).gate).toBe('passed');
    // 작업(150ms) + 게이트(400ms)를 지나서야 끝난다
    expect(Date.now() - started).toBeGreaterThanOrEqual(500);
  });

  it('쉬는 상태가 잠깐 스치기만 하면 확정하지 않는다(다음 작업이 막 시작하는 사이)', async () => {
    const session = studio.addSession({ gate: { state: 'passed', checkpoints: 1 } });
    const started = Date.now();
    setTimeout(() => studio.touch(session.item.id, { state: 'working', workingSince: new Date().toISOString() }), 50);
    setTimeout(() => studio.touch(session.item.id, { state: 'idle' }), 450);
    const result = await run(['wait', session.item.id, '--for', 'idle', '--timeout', '10']);
    expect(result.code).toBe(EXIT.ok);
    expect(Date.now() - started).toBeGreaterThanOrEqual(450);
  });

  it('게이트 판정이 없는 요청에서 gate를 기다리면 10(통과로 치지 않는다)', async () => {
    studio.options.gateResult = 'none';
    const created = await run(['new', 'p1', '질문만 할게']);
    const result = await run(['wait', created.out[0]!, '--for', 'gate', '--timeout', '10']);
    expect(result.code).toBe(EXIT.noVerdict);
  });

  it('잘못된 --for·--timeout은 스튜디오에 붙기 전에 2', async () => {
    expect((await run(['wait', 's', '--for', 'soon'])).code).toBe(EXIT.usage);
    expect((await run(['wait', 's', '--timeout', '-1'])).code).toBe(EXIT.usage);
    expect(studio.calls).toEqual([]);
  });
});

describe('wait --changed', () => {
  it('기본: 이미 쉬는 세션이면 곧장 끝난다(--changed 없이는 지금까지와 같다)', async () => {
    const session = studio.addSession({ gate: { state: 'passed', checkpoints: 1 } });
    const started = Date.now();
    const result = await run(['wait', session.item.id, '--for', 'idle', '--timeout', '10', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(JSON.parse(result.out[0]!)).toMatchObject({ phase: 'idle', gate: 'passed' });
    expect(Date.now() - started).toBeLessThan(1_000);
  });

  it('이미 쉬는 세션이라도 상태가 바뀌기 전에는 끝나지 않고, 바뀐 뒤 쉬면 끝난다', async () => {
    const session = studio.addSession({ gate: { state: 'passed', checkpoints: 1 } });
    const started = Date.now();
    setTimeout(() => studio.touch(session.item.id, { state: 'working', workingSince: new Date().toISOString() }), 300);
    setTimeout(() => studio.touch(session.item.id, { state: 'idle' }), 600);
    const result = await run(['wait', session.item.id, '--for', 'idle', '--changed', '--timeout', '10', '--json']);
    expect(result.code).toBe(EXIT.ok);
    expect(Date.now() - started).toBeGreaterThanOrEqual(600);
  });

  it('보낸 직후 기다려도 요청을 처리하고 게이트가 끝난 뒤에야 끝난다', async () => {
    studio.options.workMs = 200;
    studio.options.gateMs = 200;
    const session = studio.addSession({ gate: { state: 'passed', checkpoints: 1 } });
    const started = Date.now();
    const waiting = run(['wait', session.item.id, '--for', 'idle', '--changed', '--timeout', '10', '--json']);
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect((await run(['send', session.item.id, '다시 해 줘'])).code).toBe(EXIT.ok);
    const result = await waiting;
    expect(result.code).toBe(EXIT.ok);
    expect(session.requests).toEqual(['다시 해 줘']);
    expect(Date.now() - started).toBeGreaterThanOrEqual(400);
  });

  it('상태가 바뀌지 않으면 시간 초과(3)', async () => {
    const session = studio.addSession({ gate: { state: 'passed', checkpoints: 1 } });
    const result = await run(['wait', session.item.id, '--for', 'idle', '--changed', '--timeout', '1', '--json']);
    expect(result.code).toBe(EXIT.timeout);
  });

  it('처음 상태가 권한 대기여도 바뀌기 전에는 4로 끝나지 않는다', async () => {
    const session = studio.addSession({ state: 'working', terminal: { cli: 'up', waiting: 'permission' } });
    const result = await run(['wait', session.item.id, '--changed', '--timeout', '1']);
    expect(result.code).toBe(EXIT.timeout);
  });

  it('처음 상태를 읽지 못하면 바뀐 것으로 치지 않는다(모르는 것은 통과가 아니다)', async () => {
    const session = studio.addSession({ state: undefined as never, gate: { state: 'passed', checkpoints: 1 } });
    setTimeout(() => studio.touch(session.item.id, { state: 'working', workingSince: new Date().toISOString() }), 100);
    setTimeout(() => studio.touch(session.item.id, { state: 'idle' }), 250);
    const result = await run(['wait', session.item.id, '--for', 'idle', '--changed', '--timeout', '1']);
    expect(result.code).toBe(EXIT.timeout);
  });

  it('wait가 아닌 명령에 --changed를 주면 2', async () => {
    const session = studio.addSession();
    expect((await run(['status', session.item.id, '--changed'])).code).toBe(EXIT.usage);
  });
});

describe('events', () => {
  it('처음에 지금 세션을 알리고, 그 뒤 상태 변화를 한 줄 JSON으로 낸다', async () => {
    const session = studio.addSession();
    const controller = new AbortController();
    const lines: string[] = [];
    const running = ctlMain(['events', '--json'], { env: {}, out: (line) => lines.push(line), err: () => {}, timing: TIMING, signal: controller.signal, connect: async () => new StudioClient({ origin: `http://127.0.0.1:${studio.port}`, token: FAKE_TOKEN }) });
    await new Promise((resolve) => setTimeout(resolve, 150));
    studio.touch(session.item.id, { state: 'working' });
    await new Promise((resolve) => setTimeout(resolve, 150));
    studio.touch(session.item.id, { gate: { state: 'passed', checkpoints: 1 } });
    await new Promise((resolve) => setTimeout(resolve, 150));
    controller.abort();
    expect(await running).toBe(EXIT.ok);
    const parsed = lines.map((line) => JSON.parse(line));
    expect(parsed[0]).toMatchObject({ type: 'snapshot', session: session.item.id, phase: 'idle' });
    expect(parsed).toContainEqual(expect.objectContaining({ type: 'phase', prevPhase: 'idle', phase: 'working' }));
    expect(parsed).toContainEqual(expect.objectContaining({ type: 'gate', prevGate: 'none', gate: 'passed' }));
  });
});

describe('붙기와 인증', () => {
  it('스튜디오가 안 떠 있으면 7', async () => {
    const out: string[] = [];
    const err: string[] = [];
    const code = await ctlMain(['ls'], {
      env: {},
      out: (line) => out.push(line),
      err: (line) => err.push(line),
      connect: async () => new StudioClient({ origin: 'http://127.0.0.1:1', token: 'x' }),
    });
    expect(code).toBe(EXIT.unreachable);
    expect(err.join('\n')).toContain('스튜디오에 붙지 못했습니다');
  });

  it('로컬 토큰이 맞지 않으면 서버의 거절 이유를 보이고 1', async () => {
    const out: string[] = [];
    const err: string[] = [];
    const code = await ctlMain(['ls'], { env: {}, out: (line) => out.push(line), err: (line) => err.push(line), connect: async () => new StudioClient({ origin: `http://127.0.0.1:${studio.port}`, token: 'wrong' }) });
    expect(code).toBe(EXIT.failed);
    expect(err.join('\n')).toContain('launch');
  });

  it('--json이면 오류도 한 줄 JSON', async () => {
    const out: string[] = [];
    const code = await ctlMain(['status', 'nope', '--json'], { env: {}, out: (line) => out.push(line), err: () => {}, connect: async () => new StudioClient({ origin: `http://127.0.0.1:${studio.port}`, token: FAKE_TOKEN }) });
    expect(code).toBe(EXIT.notFound);
    expect(JSON.parse(out[0]!)).toMatchObject({ ok: false, code: 8 });
  });

  it('인증을 켠 서버: 이름과 토큰으로 로그인해 받은 쿠키로 요청한다', async () => {
    studio.options.requireCookie = 'b_studio_session=signed.value';
    studio.addSession();
    const client = await connectStudio({ JANGSEUNG_URL: `http://127.0.0.1:${studio.port}`, JANGSEUNG_USER: 'beomsu', JANGSEUNG_TOKEN: 'secret-token' }, {});
    expect((await client.agents()).items).toHaveLength(1);
    expect(studio.calls[0]).toBe('POST /api/auth/login');
  });

  it('인증을 켠 서버: 토큰이 틀리면 7, 이름·토큰이 없으면 2', async () => {
    const url = `http://127.0.0.1:${studio.port}`;
    await expect(connectStudio({ JANGSEUNG_URL: url, JANGSEUNG_USER: 'beomsu', JANGSEUNG_TOKEN: 'wrong' }, {})).rejects.toMatchObject({ code: EXIT.unreachable });
    await expect(connectStudio({ JANGSEUNG_URL: url }, {})).rejects.toMatchObject({ code: EXIT.usage });
    await expect(connectStudio({}, { url: 'ftp://x' })).rejects.toMatchObject({ code: EXIT.usage });
    await expect(connectStudio({}, { url: 'http://x/api?a=1' })).rejects.toMatchObject({ code: EXIT.usage });
  });
});

describe('스크립트 제어도 desk와 같은 로그인 코드를 쓴다', () => {
  it('로그인 요청이 302로 다른 곳을 가리키면 따라가지 않고 7로 실패한다', async () => {
    studio.options.redirectTo = 'http://127.0.0.1:9/steal';
    const error = await connectStudio({ JANGSEUNG_URL: `http://127.0.0.1:${studio.port}`, JANGSEUNG_USER: 'beomsu', JANGSEUNG_TOKEN: 'secret-token' }, {}).catch((caught: unknown) => caught as { code: number; message: string });
    expect(error).toMatchObject({ code: EXIT.unreachable });
    expect(String((error as { message: string }).message)).toContain('다른 주소');
  });

  it('서버가 이름이 다른 쿠키를 주면 쓰지 않고 7로 실패한다', async () => {
    studio.options.auth = { users: { beomsu: 'secret-token' } };
    studio.options.loginSetCookie = ['other=abc; Path=/'];
    await expect(connectStudio({ JANGSEUNG_URL: `http://127.0.0.1:${studio.port}`, JANGSEUNG_USER: 'beomsu', JANGSEUNG_TOKEN: 'secret-token' }, {})).rejects.toMatchObject({ code: EXIT.unreachable });
  });
});

describe('사용법', () => {
  it('stop은 --session 없이는 이 진입점이 아니다(스튜디오 끄기와 겹치지 않는다)', async () => {
    expect((await run(['stop'])).code).toBe(EXIT.usage);
    expect((await run(['stop', '--session', ''])).code).toBe(EXIT.usage);
    expect(studio.calls).toEqual([]);
  });

  it('인자 개수가 틀리면 2', async () => {
    expect((await run(['send', 's'])).code).toBe(EXIT.usage);
    expect((await run(['keys', 's'])).code).toBe(EXIT.usage);
    expect((await run(['new', 'p1'])).code).toBe(EXIT.usage);
    expect((await run(['ls', 'extra'])).code).toBe(EXIT.usage);
    expect((await run(['wait'])).code).toBe(EXIT.usage);
  });
});
