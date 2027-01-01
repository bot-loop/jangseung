import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { findStudio, parseSse, StudioClient, INPUT_CHUNK } from './client';

interface Seen {
  method: string;
  url: string;
  headers: IncomingMessage['headers'];
  body: string;
}

let server: Server;
let origin: string;
let seen: Seen[];
let handler: (req: IncomingMessage, res: ServerResponse, body: string) => void;

beforeEach(async () => {
  seen = [];
  handler = (_req, res) => res.end('{}');
  server = createServer((req, res) => {
    let body = '';
    req.on('data', (chunk) => (body += chunk));
    req.on('end', () => {
      seen.push({ method: req.method ?? '', url: req.url ?? '', headers: req.headers, body });
      handler(req, res, body);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

afterEach(async () => {
  server.closeAllConnections();
  await new Promise<void>((resolve) => server.close(() => resolve()));
});

describe('스튜디오 찾기', () => {
  let home: string;
  beforeEach(async () => {
    home = await mkdtemp(path.join(tmpdir(), 'desk-home-'));
  });
  afterEach(async () => {
    await rm(home, { recursive: true, force: true });
  });

  const launchFile = async (name: string, text: string) => {
    const dir = path.join(home, '.cache', 'b-studio', 'launch');
    await mkdir(dir, { recursive: true });
    await writeFile(path.join(dir, name), text);
  };
  const port = () => Number(new URL(origin).port);
  const asStudio = () => (handler = (_req, res) => res.end('{"app":"b-studio"}'));
  /** 확인 요청은 상태 확인 하나뿐이고 쿠키가 없어야 한다 */
  const expectOnlyHealthAsked = () => expect(seen.map((one) => [one.method, one.url, one.headers.cookie])).toEqual([['GET', '/api/health', undefined]]);

  it('launch가 남긴 PID 파일의 포트와 로컬 토큰으로 이 컴퓨터 주소를 만든다', async () => {
    asStudio();
    await launchFile('studio.pid', JSON.stringify({ pid: 1, port: port(), mode: 'local' }));
    await launchFile('local-token', 'tok\n');
    expect(await findStudio({ HOME: home }, {})).toEqual({ origin, token: 'tok' });
    expectOnlyHealthAsked();
  });

  it('포트를 주면 그것을 쓰고, 토큰 파일 자리는 스튜디오와 같은 환경 변수를 따른다', async () => {
    asStudio();
    const file = path.join(home, 'token');
    await writeFile(file, 'abc');
    // 토큰 파일을 따로 정했으면 launch가 띄운 서버의 토큰이 아니므로 그 포트와 견주지 않는다
    await launchFile('studio.pid', JSON.stringify({ pid: process.pid, port: 1 }));
    expect(await findStudio({ HOME: home, JANGSEUNG_LOCAL_TOKEN_FILE: file }, { port: port() })).toEqual({ origin, token: 'abc' });
  });

  it('토큰이 없으면 launch로 띄우라고 알린다', async () => {
    const found = await findStudio({ HOME: home }, { port: 3101 });
    expect('error' in found && found.error).toContain('jangseung launch');
  });

  it.each([['없으면', undefined], ['깨졌으면', '{'], ['포트가 없으면', '{"pid":1}']])('PID 파일이 %s 포트를 짐작하지 않고 꺼져 있다고 알린다', async (_name, text) => {
    await launchFile('local-token', 'tok\n');
    if (text !== undefined) await launchFile('studio.pid', text);
    const found = await findStudio({ HOME: home }, {});
    expect('error' in found && found.error).toContain('스튜디오가 꺼져 있습니다');
  });

  it.each([
    ['404', (res: ServerResponse) => res.writeHead(404).end('{}')],
    ['표지가 다른 JSON', (res: ServerResponse) => res.end('{"app":"other"}')],
    ['HTML', (res: ServerResponse) => res.end('<html>b-studio</html>')],
    ['다른 곳으로 보냄', (res: ServerResponse) => res.writeHead(302, { location: '/elsewhere' }).end()],
  ])('그 포트가 스튜디오가 아니면(%s) 토큰을 싣지 않고 멈춘다', async (_name, answer) => {
    handler = (req, res) => (req.url === '/elsewhere' ? res.end('{"app":"b-studio"}') : answer(res));
    await launchFile('local-token', 'tok\n');
    const found = await findStudio({ HOME: home }, { port: port() });
    expect('error' in found && found.error).toContain(`포트 ${port()}에서 답하는 프로그램은 스튜디오가 아닙니다`);
    expectOnlyHealthAsked();
  });

  it('launch가 띄운 스튜디오가 살아 있으면 그 토큰을 다른 포트에 보내지 않는다(표지는 흉내 낼 수 있다)', async () => {
    asStudio();
    await launchFile('local-token', 'tok\n');
    await launchFile('studio.pid', JSON.stringify({ pid: process.pid, port: 1 }));
    const found = await findStudio({ HOME: home }, { port: port() });
    expect('error' in found && found.error).toContain('떠 있는 스튜디오는 포트 1입니다');
    // 소켓으로만 듣는 스튜디오의 기록에는 포트가 0이다
    await launchFile('studio.pid', JSON.stringify({ pid: process.pid, port: 0 }));
    const socketOnly = await findStudio({ HOME: home }, { port: port() });
    expect('error' in socketOnly && socketOnly.error).toContain('포트를 열지 않았습니다');
    expect(seen).toEqual([]);
  });

  it('PID 파일의 프로세스가 끝났으면 --port로 준 스튜디오에 붙는다', async () => {
    asStudio();
    await launchFile('local-token', 'tok\n');
    await launchFile('studio.pid', JSON.stringify({ pid: 2 ** 22 + 1, port: 1 }));
    expect(await findStudio({ HOME: home }, { port: port() })).toEqual({ origin, token: 'tok' });
  });

  it('닿지 않으면 그 주소와 띄우는 법을 알린다', async () => {
    await launchFile('local-token', 'tok\n');
    handler = (req) => req.socket.destroy();
    const found = await findStudio({ HOME: home }, { port: port() });
    expect('error' in found && found.error).toMatch(new RegExp(`${origin}\\)에 닿지 못했습니다.*jangseung launch`));
  });
});

describe('SSE 해석', () => {
  it('조각난 입력을 이어 붙여 data 줄만 꺼내고 주석 줄은 버린다', () => {
    const first = parseSse('', 'data: {"a":1}\n\n: ping\n\ndata: {"b"');
    expect(first.events).toEqual(['{"a":1}']);
    const second = parseSse(first.rest, ':2}\n\n');
    expect(second.events).toEqual(['{"b":2}']);
    expect(second.rest).toBe('');
  });
});

describe('스튜디오 손님', () => {
  it('요청마다 로컬 토큰 쿠키를 싣고 Origin은 싣지 않는다', async () => {
    handler = (_req, res) => res.end(JSON.stringify({ items: [{ id: 's1' }], totals: {} }));
    const client = new StudioClient({ origin, token: 'tok' });
    expect((await client.agents()).items).toEqual([{ id: 's1' }]);
    expect(seen[0]!.url).toBe('/api/agents');
    expect(seen[0]!.headers.cookie).toBe('b_studio_local=tok');
    expect(seen[0]!.headers.origin).toBeUndefined();
  });

  it('오류 응답은 서버가 준 문구로 던진다', async () => {
    handler = (_req, res) => {
      res.statusCode = 409;
      res.end(JSON.stringify({ error: '고른 AI를 쓸 수 없습니다' }));
    };
    await expect(new StudioClient({ origin, token: 't' }).open('s1', 80, 24)).rejects.toThrow('고른 AI를 쓸 수 없습니다');
  });

  it('터미널 열기·크기·입력은 세션별 터미널 API로 보내고, 긴 입력은 차례대로 나눠 보낸다', async () => {
    const client = new StudioClient({ origin, token: 't' });
    await client.open('s1', 80, 24);
    await client.resize('s1', 100, 30);
    const long = 'x'.repeat(INPUT_CHUNK + 5);
    await client.input('s1', long);
    expect(seen.map((request) => [request.method, request.url, JSON.parse(request.body).action])).toEqual([
      ['POST', '/api/sessions/s1/terminal', 'open'],
      ['POST', '/api/sessions/s1/terminal', 'resize'],
      ['POST', '/api/sessions/s1/terminal', 'input'],
      ['POST', '/api/sessions/s1/terminal', 'input'],
    ]);
    expect(JSON.parse(seen[2]!.body).data).toHaveLength(INPUT_CHUNK);
    expect(JSON.parse(seen[3]!.body).data).toBe('xxxxx');
  });

  it('나눌 자리가 이모지 한가운데면 이모지를 쪼개지 않고 앞에서 나눈다(#860)', async () => {
    const client = new StudioClient({ origin, token: 't' });
    await client.input('s1', `${'x'.repeat(INPUT_CHUNK - 1)}😀y`);
    const parts = seen.map((request) => JSON.parse(request.body).data as string);
    expect(parts).toEqual(['x'.repeat(INPUT_CHUNK - 1), '😀y']);
  });

  it('새 요청은 터미널로 보내 달라고(terminal: true) 세션 API에 보낸다', async () => {
    handler = (_req, res) => {
      res.statusCode = 201;
      res.end(JSON.stringify({ session: { id: 'new' }, routing: { backend: 'codex' }, terminal: { opened: true, pasted: true } }));
    };
    const client = new StudioClient({ origin, token: 't' });
    const result = await client.start({ projectId: 'p1', request: '주문 목록', choice: 'rules' });
    expect(result.session.id).toBe('new');
    expect(JSON.parse(seen[0]!.body)).toEqual({ projectId: 'p1', route: 'rules', request: '주문 목록', intent: 'build', terminal: true });
    await client.start({ projectId: 'p1', request: 'x', choice: 'codex' });
    expect(JSON.parse(seen[1]!.body)).toEqual({ projectId: 'p1', route: 'direct', backend: 'codex', request: 'x', intent: 'build', terminal: true });
    // 계정까지 고르면(#885) 그 계정 id를 함께 보낸다
    await client.start({ projectId: 'p1', request: 'x', choice: 'codex@acct-1a2b3c4d' });
    expect(JSON.parse(seen[2]!.body)).toEqual({ projectId: 'p1', route: 'direct', backend: 'codex', accountId: 'acct-1a2b3c4d', request: 'x', intent: 'build', terminal: true });
  });

  it('서버의 실험 기능 스위치를 health에서 읽는다. 값이 없는 옛 스튜디오면 모른다(ADR-200)', async () => {
    const client = new StudioClient({ origin, token: 't' });
    handler = (_req, res) => res.end(JSON.stringify({ status: 'ok', app: 'b-studio', terminal: true, experimental: false, apiVersion: 1 }));
    expect(await client.serverExperimental()).toBe(false);
    expect(seen[0]!.url).toBe('/api/health');
    handler = (_req, res) => res.end(JSON.stringify({ status: 'ok', app: 'b-studio', terminal: true, experimental: true, apiVersion: 1 }));
    expect(await client.serverExperimental()).toBe(true);
    handler = (_req, res) => res.end(JSON.stringify({ status: 'ok', app: 'b-studio', terminal: true, apiVersion: 1 }));
    expect(await client.serverExperimental()).toBeUndefined();
  });

  it('계정 목록을 읽는다(#885)', async () => {
    handler = (_req, res) => {
      res.end(JSON.stringify({ accounts: [{ id: 'codex', name: '기본', backend: 'codex', builtin: true }] }));
    };
    const accounts = await new StudioClient({ origin, token: 't' }).accounts();
    expect(accounts).toEqual([{ id: 'codex', name: '기본', backend: 'codex', builtin: true }]);
    expect(seen[0]!.url).toBe('/api/ai-accounts');
  });

  it('등록에서 빼기와 다시 잇기 API를 부른다', async () => {
    handler = (_req, res) => res.end(JSON.stringify({ id: 'p1', path: '/new', written: [], excluded: false }));
    const client = new StudioClient({ origin, token: 't' });
    await client.removeProject('p 1');
    await client.relinkProject('p1', '/new', { test: ['true'] });
    expect(seen.map((entry) => `${entry.method} ${entry.url}`)).toEqual(['DELETE /api/projects/p%201', 'POST /api/projects/p1/relink']);
    expect(JSON.parse(seen[1]!.body)).toEqual({ path: '/new', workspace: { test: ['true'] } });
  });

  it('기록 화면과 세션 자세히가 쓰는 API를 부른다(#891)', async () => {
    handler = (req, res) => {
      if (req.url?.includes('/checkpoints/abc') && req.method === 'GET') return res.end(JSON.stringify({ patch: 'diff --git a/x b/x' }));
      if (req.url?.endsWith('/export') && req.method === 'POST') return res.end(JSON.stringify({ sha: 'abc', commits: 1, forced: false, pullRequest: { url: 'https://example.test/pr/1', created: true } }));
      res.end(JSON.stringify({ ok: true, rows: [], excluded: { asks: 0, unfinished: 0 }, report: { projectId: 'p1' }, id: 's1', checkpoints: [] }));
    };
    const client = new StudioClient({ origin, token: 't' });
    await client.routingStats();
    await client.routingStats('2026-10-16T00:00:00.000Z');
    await client.tokenReport('p 1', '2026-10-16T00:00:00.000Z');
    await client.tokenReport('p1');
    await client.session('s/1');
    expect(await client.checkpointPatch('s1', 'abc')).toBe('diff --git a/x b/x');
    await client.restoreCheckpoint('s1', 'abc');
    await client.reverify('s1', 'abc');
    await client.deleteSession('s1');
    await client.exportPreview('s1');
    expect((await client.exportSession('s1', true)).pullRequest?.url).toBe('https://example.test/pr/1');
    await client.reviewRound('s1', true);
    await client.resolveFinding('s1', { round: 2, findingIndex: 0, reason: '오탐' });
    expect(seen.map((entry) => `${entry.method} ${entry.url}`)).toEqual([
      'GET /api/routing/stats',
      'GET /api/routing/stats?from=2026-10-16T00%3A00%3A00.000Z',
      'GET /api/projects/p%201/token-report?from=2026-10-16T00%3A00%3A00.000Z',
      'GET /api/projects/p1/token-report',
      'GET /api/sessions/s%2F1',
      'GET /api/sessions/s1/checkpoints/abc',
      'POST /api/sessions/s1/checkpoints/abc/restore',
      'POST /api/sessions/s1/checkpoints/abc/reverify',
      'POST /api/sessions/s1/delete',
      'POST /api/sessions/s1/export/preview',
      'POST /api/sessions/s1/export',
      'POST /api/sessions/s1/review',
      'POST /api/sessions/s1/review/resolve',
    ]);
    expect(JSON.parse(seen[10]!.body)).toEqual({ pullRequest: true });
    expect(JSON.parse(seen[11]!.body)).toEqual({ restart: true });
    expect(JSON.parse(seen[12]!.body)).toEqual({ round: 2, findingIndex: 0, reason: '오탐' });
  });

  it('설정 화면이 계정·로그인·규칙을 다루는 요청을 보낸다(#890)', async () => {
    handler = (req, res) => {
      if (req.url === '/api/ai-accounts' && req.method === 'POST') res.end(JSON.stringify({ account: { id: 'acct-1', name: '피오', backend: 'codex', configDir: '/h/x' } }));
      else if (req.url?.endsWith('/status')) res.end(JSON.stringify({ status: { connected: true, installed: true } }));
      else if (req.url?.endsWith('/login') && req.method === 'POST') res.end(JSON.stringify({ spawnable: true, progress: { state: 'running', lines: [] } }));
      else if (req.url === '/api/routing/rules' && req.method === 'GET') res.end(JSON.stringify({ rules: { rules: [] }, allowed: ['codex'], defaultBackend: 'codex' }));
      else if (req.url === '/api/routing/rules') res.end(JSON.stringify({ rules: { rules: [{ when: {}, backend: 'codex' }] } }));
      else res.end(JSON.stringify({ account: { id: 'acct-1', name: '마르코', backend: 'codex' }, progress: { state: 'cancelled', lines: [] }, ok: true }));
    };
    const client = new StudioClient({ origin, token: 't' });
    expect(await client.addAccount({ name: '피오', backend: 'codex', configDir: '~/x' })).toMatchObject({ id: 'acct-1' });
    expect(await client.updateAccount('acct-1', { name: '마르코', sprite: '' })).toMatchObject({ name: '마르코' });
    await client.removeAccount('acct-1');
    expect(await client.accountStatus('acct-1')).toEqual({ connected: true, installed: true });
    expect(await client.startLogin('acct-1')).toEqual({ spawnable: true, progress: { state: 'running', lines: [] } });
    expect(await client.loginProgress('acct-1')).toMatchObject({ state: 'cancelled' });
    expect(await client.cancelLogin('acct-1')).toMatchObject({ state: 'cancelled' });
    expect(await client.rules()).toEqual({ rules: { rules: [] }, allowed: ['codex'], defaultBackend: 'codex' });
    expect(await client.saveRules({ rules: [{ when: {}, backend: 'codex' }] })).toEqual({ rules: [{ when: {}, backend: 'codex' }] });
    expect(seen.map((entry) => `${entry.method} ${entry.url}`)).toEqual([
      'POST /api/ai-accounts',
      'PATCH /api/ai-accounts/acct-1',
      'DELETE /api/ai-accounts/acct-1',
      'GET /api/ai-accounts/acct-1/status',
      'POST /api/ai-accounts/acct-1/login',
      'GET /api/ai-accounts/acct-1/login',
      'DELETE /api/ai-accounts/acct-1/login',
      'GET /api/routing/rules',
      'PUT /api/routing/rules',
    ]);
    expect(JSON.parse(seen[0]!.body)).toEqual({ name: '피오', backend: 'codex', configDir: '~/x' });
    expect(JSON.parse(seen[1]!.body)).toEqual({ name: '마르코', sprite: '' });
    expect(JSON.parse(seen[8]!.body)).toEqual({ rules: [{ when: {}, backend: 'codex' }] });
  });

  it('계정마다의 사용량 한도를 묻고, 다시 읽기는 refresh=1로 청한다(#889)', async () => {
    const accounts = [{ id: 'codex', backend: 'codex', name: '기본', status: 'ok', windows: [{ kind: 'weekly', usedPercent: 26 }], source: 'codex-app-server' }];
    handler = (_req, res) => {
      res.end(JSON.stringify({ accounts, warning: '계정 목록 파일을 읽지 못했습니다' }));
    };
    const client = new StudioClient({ origin, token: 't' });
    expect(await client.limits()).toEqual({ accounts, warning: '계정 목록 파일을 읽지 못했습니다' });
    await client.limits(true);
    expect(seen.map((entry) => entry.url)).toEqual(['/api/usage/limits', '/api/usage/limits?refresh=1']);
  });

  it('오늘·최근 7일 쓴 양을 묻는다(#925)', async () => {
    const spend = { today: { tokens: 5, estimated: false, missingPrice: false, rows: [] }, week: { tokens: 5, estimated: false, missingPrice: false, rows: [] } };
    handler = (_req, res) => {
      res.end(JSON.stringify(spend));
    };
    const client = new StudioClient({ origin, token: 't' });
    expect(await client.spend()).toEqual(spend);
    expect(seen.map((entry) => entry.url)).toEqual(['/api/usage/spend']);
  });

  it('여러 AI 비교의 목록·보기·만들기·승자·지우기를 fleets API로 보낸다(#892)', async () => {
    handler = (_req, res) => res.end('[]');
    const client = new StudioClient({ origin, token: 't' });
    await client.fleets();
    await client.fleet('f 1');
    await client.createFleet({ projectId: 'shop', request: '검색', candidates: [{ backend: 'codex', accountId: 'acct-pio' }, { backend: 'claude-code', model: 'sonnet' }] });
    await client.chooseFleetWinner('f1', 's1');
    await client.deleteFleet('f1');
    expect(seen.map((entry) => `${entry.method} ${entry.url} ${entry.body}`)).toEqual([
      'GET /api/fleets ',
      'GET /api/fleets/f%201 ',
      'POST /api/fleets {"projectId":"shop","request":"검색","candidates":[{"backend":"codex","accountId":"acct-pio"},{"backend":"claude-code","model":"sonnet"}],"runner":"terminal"}',
      'POST /api/fleets/f1/winner {"sessionId":"s1"}',
      'POST /api/fleets/f1/delete ',
    ]);
  });

  it('작업 나누기 계획은 레인을 세션 터미널에서 돌리라고(runner: terminal) 보낸다', async () => {
    handler = (_req, res) => res.end('{}');
    const client = new StudioClient({ origin, token: 't' });
    await client.createPlan('shop', '검색 추가');
    expect(seen[0]!.method).toBe('POST');
    expect(seen[0]!.url).toBe('/api/task-plans');
    expect(JSON.parse(seen[0]!.body)).toEqual({ projectId: 'shop', request: '검색 추가', runner: 'terminal' });
  });

  it('명세 파일은 경로만 보내고, 작업의 시작 승인은 그 작업의 주소로 보낸다(#2047)', async () => {
    handler = (_req, res) => res.end('{}');
    const client = new StudioClient({ origin, token: 't' });
    await client.createFilePlan('shop', 'plans/a.yaml', true);
    await client.answerPlanTask('p 1', 'api', false, '내일');
    await client.answerPlanTask('p1', 'api', true);
    expect(seen.map((call) => [call.method, call.url, JSON.parse(call.body)])).toEqual([
      ['POST', '/api/task-plans', { projectId: 'shop', planFile: 'plans/a.yaml', start: true, runner: 'terminal' }],
      ['POST', '/api/task-plans/p%201/tasks/api/approval', { approve: false, reason: '내일' }],
      ['POST', '/api/task-plans/p1/tasks/api/approval', { approve: true }],
    ]);
  });

  it('요구사항·문서 화면이 세션의 요구사항·테스트·문서·현황 API를 부른다(#894)', async () => {
    handler = (req, res) => {
      if (req.url?.includes('/docs/content') && req.method === 'GET') res.end(JSON.stringify({ path: 'docs/a b.md', content: '# 제목' }));
      else if (req.url?.endsWith('/docs')) res.end(JSON.stringify({ docs: [{ path: 'README.md', title: '쇼핑몰' }] }));
      else res.end(JSON.stringify({ exists: true, requirements: [], assumptions: [], manualSteps: [] }));
    };
    const client = new StudioClient({ origin, token: 't' });
    await client.requirements('s/1');
    await client.tests('s1');
    expect(await client.docs('s1')).toEqual([{ path: 'README.md', title: '쇼핑몰' }]);
    expect(await client.doc('s1', 'docs/a b.md')).toBe('# 제목');
    await client.saveDoc('s1', 'docs/a.md', '본문');
    await client.projectStatus('s1');
    await client.verifyRequirement('s1', 'R1', '손으로 확인');
    await client.clearVerification('s1', 'R1');
    await client.applyRequirements('s1', { requirements: [] });
    expect(seen.map((entry) => `${entry.method} ${entry.url}`)).toEqual([
      'GET /api/sessions/s%2F1/requirements',
      'GET /api/sessions/s1/tests',
      'GET /api/sessions/s1/docs',
      'GET /api/sessions/s1/docs/content?path=docs%2Fa+b.md',
      'POST /api/sessions/s1/docs/content',
      'GET /api/sessions/s1/status',
      'POST /api/sessions/s1/requirements/verify',
      'DELETE /api/sessions/s1/requirements/verify',
      'POST /api/sessions/s1/requirements/apply',
    ]);
    expect(JSON.parse(seen[4]!.body)).toEqual({ path: 'docs/a.md', content: '본문' });
    expect(JSON.parse(seen[6]!.body)).toEqual({ requirementId: 'R1', note: '손으로 확인' });
    expect(JSON.parse(seen[7]!.body)).toEqual({ requirementId: 'R1' });
    expect(JSON.parse(seen[8]!.body)).toEqual({ requirements: [], assumptions: [], manualSteps: [] });
  });

  it('서버가 준 글의 터미널 제어 순서(클립보드 쓰기·화면 지우기)를 받는 자리에서 지운다. 터미널 바이트(data)는 그대로 둔다', async () => {
    // AI가 만든 글(마지막 답·활동·오류 사유)에 든 OSC 52가 desk 화면으로 나가면 보는 사람의 클립보드를 바꾼다
    const EVIL = '\x1b]52;c;SEFDS0VE\x07\x1b[2J\x9b2J';
    const has = (value: unknown) => /\x1b|\x9b|\x07/.test(JSON.stringify(value));
    const item = { id: 's1', kind: 'session', title: `제목${EVIL}`, projectName: `p${EVIL}`, state: 'error', lastActivityAt: '2026-10-26T00:00:00Z', lastMessage: `답${EVIL}\n둘째 줄`, agents: [{ id: 'a', activity: `활동${EVIL}` }] };
    const bytes = Buffer.from(`\x1b[31m빨강${EVIL}`).toString('base64');
    handler = (req, res) => {
      if (req.url === '/api/agents') return res.end(JSON.stringify({ items: [item], totals: {} }));
      if (req.url === '/api/sessions/s1/terminal') {
        res.statusCode = 409;
        return res.end(JSON.stringify({ error: `거절${EVIL}` }));
      }
      res.setHeader('content-type', 'text/event-stream');
      if (req.url === '/api/agents/stream') return void res.write(`data: ${JSON.stringify({ type: 'full', items: [item], totals: {} })}\n\n`);
      if (req.url?.startsWith('/api/terminals/stream')) {
        res.write(`data: ${JSON.stringify({ id: 's1', message: { kind: 'data', data: bytes } })}\n\n`);
        return void res.write(`data: ${JSON.stringify({ id: 's1', message: { kind: 'warning', message: `경고${EVIL}` } })}\n\n`);
      }
      if (req.url === '/api/sessions/s1/events') return void res.write(`data: ${JSON.stringify({ type: 'log', line: `로그${EVIL}` })}\n\n`);
    };
    const client = new StudioClient({ origin, token: 't' });
    const listed = (await client.agents()).items[0]!;
    expect(has(listed)).toBe(false);
    expect(listed).toMatchObject({ title: '제목', projectName: 'p', lastMessage: '답\n둘째 줄' });
    await expect(client.open('s1', 80, 24)).rejects.toThrow(/^거절$/);

    const streamed: unknown[] = [];
    const agents = new AbortController();
    await client.agentsStream((overview) => {
      streamed.push(overview.items);
      agents.abort();
    }, agents.signal);
    expect(streamed).toHaveLength(1);
    expect(has(streamed)).toBe(false);

    const terminal: Array<{ kind: string; data?: string; message?: string }> = [];
    const term = new AbortController();
    await client.stream(['s1'], (_id, message) => {
      terminal.push(message as never);
      if (terminal.length === 2) term.abort();
    }, term.signal);
    expect(terminal[0]).toEqual({ kind: 'data', data: bytes });
    expect(terminal[1]).toEqual({ kind: 'warning', message: '경고' });

    const events: unknown[] = [];
    const ev = new AbortController();
    await client.sessionEvents('s1', (event) => {
      events.push(event);
      ev.abort();
    }, ev.signal);
    expect(events).toEqual([{ type: 'log', line: '로그' }]);
  });

  it('통로(목록·터미널·세션 이벤트)를 열지 못했을 때의 서버 오류 글도 제어 순서를 지운다', async () => {
    handler = (_req, res) => {
      res.statusCode = 500;
      res.end(JSON.stringify({ error: '실패\x1b]52;c;SEFDS0VE\x07\x1b[2J' }));
    };
    const client = new StudioClient({ origin, token: 't' });
    const signal = new AbortController().signal;
    await expect(client.agentsStream(() => {}, signal)).rejects.toThrow(/^실패$/);
    await expect(client.stream(['s1'], () => {}, signal)).rejects.toThrow(/^실패$/);
    await expect(client.sessionEvents('s1', () => {}, signal)).rejects.toThrow(/^실패$/);
  });

  it('묶음 통로를 열어 세션별 메시지를 넘기고, 끊으면 끝난다', async () => {
    handler = (_req, res) => {
      res.setHeader('content-type', 'text/event-stream');
      res.write(`data: ${JSON.stringify({ id: 's1', message: { kind: 'data', data: Buffer.from('hi').toString('base64') } })}\n\n`);
      res.write(': ping\n\n');
      res.write(`data: ${JSON.stringify({ id: 's2', message: { kind: 'cli', alive: true } })}\n\n`);
    };
    const client = new StudioClient({ origin, token: 't' });
    const controller = new AbortController();
    const got: Array<[string, string]> = [];
    const done = client.stream(['s1', 's2'], (id, message) => {
      got.push([id, message.kind]);
      if (got.length === 2) controller.abort();
    }, controller.signal);
    await done;
    expect(seen[0]!.url).toBe('/api/terminals/stream?ids=s1%2Cs2');
    expect(got).toEqual([
      ['s1', 'data'],
      ['s2', 'cli'],
    ]);
  });

  it('목록 통로(#923): 처음 전체를 받고 바뀐 조각을 합쳐 전체 목록으로 넘긴다', async () => {
    const base = { kind: 'session', title: 't', projectName: 'p', state: 'idle', lastActivityAt: '2026-10-26T00:00:00Z' };
    handler = (_req, res) => {
      res.setHeader('content-type', 'text/event-stream');
      res.write(`data: ${JSON.stringify({ type: 'full', items: [{ ...base, id: 'a' }, { ...base, id: 'b' }], totals: {} })}\n\n`);
      res.write(': ping\n\n');
      res.write(`data: ${JSON.stringify({ type: 'delta', items: [{ ...base, id: 'b', state: 'working' }, { ...base, id: 'c' }], removed: ['a'], order: ['b', 'c'] })}\n\n`);
    };
    const client = new StudioClient({ origin, token: 't' });
    const controller = new AbortController();
    const got: Array<Array<[string, string]>> = [];
    await client.agentsStream((overview) => {
      got.push(overview.items.map((entry) => [entry.id, entry.state]));
      if (got.length === 2) controller.abort();
    }, controller.signal);
    expect(seen[0]!.url).toBe('/api/agents/stream');
    expect(got).toEqual([
      [
        ['a', 'idle'],
        ['b', 'idle'],
      ],
      [
        ['b', 'working'],
        ['c', 'idle'],
      ],
    ]);
  });

  it('목록 통로(#923): 옛 스튜디오가 404로 답하면 상태와 함께 실패한다', async () => {
    handler = (_req, res) => {
      res.statusCode = 404;
      res.end(JSON.stringify({ error: '없는 주소' }));
    };
    const client = new StudioClient({ origin, token: 't' });
    await expect(client.agentsStream(() => {}, new AbortController().signal)).rejects.toMatchObject({ status: 404 });
  });
});
