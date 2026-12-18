import { execFile } from 'node:child_process';
import { appendFile, chmod, mkdir, mkdtemp, readFile, realpath, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CheckpointError, CheckpointStore, findNestedGitRepos, isIndexLockFailure, redactCredentials, RemoteConflictError, StagedMismatchError } from './checkpoints';
import { formatIncompleteTrailer, formatVerifyTrailer, formatWorkflowTrailer, WORKFLOW_IMPACT_TRAILER } from './workflow';

// 이 파일의 테스트는 실제 git 하위 프로세스를 여러 번 띄운다(clone·commit·push·fetch). 전체 테스트가 함께 도는 부하에서는
// 기본 5초를 넘겨 실패한 적이 여러 번 있다(단독으로는 항상 통과). 파일 전체에 넉넉한 제한 시간을 준다
vi.setConfig({ testTimeout: 30_000 });

const execFileAsync = promisify(execFile);

let root: string;
const savedEnv = { global: process.env.GIT_CONFIG_GLOBAL, nosystem: process.env.GIT_CONFIG_NOSYSTEM };

beforeEach(async () => {
  root = await mkdtemp(path.join(tmpdir(), 'checkpoints-test-'));
  // 개발자 PC의 전역 git 설정에 영향받지 않도록 빈 설정으로 시작한다
  const globalConfig = path.join(root, '..', `${path.basename(root)}.gitconfig`);
  await writeFile(globalConfig, '');
  process.env.GIT_CONFIG_GLOBAL = globalConfig;
  process.env.GIT_CONFIG_NOSYSTEM = '1';

  await mkdir(path.join(root, 'api/src'), { recursive: true });
  await writeFile(path.join(root, 'api/src/Order.java'), 'class Order {}\n');
});

afterEach(() => {
  process.env.GIT_CONFIG_GLOBAL = savedEnv.global;
  process.env.GIT_CONFIG_NOSYSTEM = savedEnv.nosystem;
  if (savedEnv.global === undefined) delete process.env.GIT_CONFIG_GLOBAL;
  if (savedEnv.nosystem === undefined) delete process.env.GIT_CONFIG_NOSYSTEM;
});

const write = (file: string, content: string) => writeFile(path.join(root, file), content);
const read = (file: string) => readFile(path.join(root, file), 'utf8');

/** #1879 ③: 시크릿 찾기를 만든 근거가 커밋 직전에 그대로인가(`SecretFinder.basisUnchanged`). 거짓이거나 던지면 커밋하지 않고 아무것도 스테이징해 두지 않는다 */
describe('CheckpointStore 커밋 직전 확인(#1879)', () => {
  const finderWith = (basisUnchanged: (() => Promise<boolean>) | undefined) => Object.assign((_text: string): string[] => [], basisUnchanged ? { basisUnchanged } : {});

  async function staged(store: CheckpointStore): Promise<string> {
    return (await execFileAsync('git', ['-C', root, 'diff', '--cached', '--name-only'])).stdout.trim();
  }

  for (const [name, call] of [
    ['commit', (store: CheckpointStore, findSecrets: ReturnType<typeof finderWith>) => store.commit('요청: 메모', undefined, { findSecrets })],
    ['commitPaths', (store: CheckpointStore, findSecrets: ReturnType<typeof finderWith>) => store.commitPaths(['api/src/Order.java'], '요청: 메모', undefined, { findSecrets })],
  ] as const) {
    it(`${name}: 근거가 달라졌거나 확인하지 못하면 커밋하지 않고 스테이징도 남기지 않는다`, async () => {
      const store = new CheckpointStore(root);
      await store.init();
      await write('api/src/Order.java', 'class Order { int n = 1; }\n');
      const head = (await execFileAsync('git', ['-C', root, 'rev-parse', 'HEAD'])).stdout.trim();
      for (const basisUnchanged of [async () => false, async () => Promise.reject(new Error('읽지 못함')), async () => undefined as unknown as boolean]) {
        await expect(call(store, finderWith(basisUnchanged))).rejects.toThrow(/studio\.yaml이 바뀌었거나|훅이 답하지 못했/);
        expect((await execFileAsync('git', ['-C', root, 'rev-parse', 'HEAD'])).stdout.trim()).toBe(head);
        expect(await staged(store)).toBe('');
      }
    });

    it(`${name}: 근거가 그대로면 지금처럼 커밋한다`, async () => {
      const store = new CheckpointStore(root);
      await store.init();
      await write('api/src/Order.java', 'class Order { int n = 1; }\n');
      let asked = 0;
      expect(await call(store, finderWith(async () => (asked++, true)))).toMatchObject({ files: ['api/src/Order.java'] });
      expect(asked).toBe(1);
    });

    /** #1911: 근거를 주지 않은 찾기는 확인할 수 없으니 코어가 커밋하지 않는다(신고를 빠뜨린 호출이 확인 없이 지나가지 못한다) */
    it(`${name}: 근거를 주지 않은 찾기는 커밋하지 않고 스테이징도 남기지 않는다`, async () => {
      const store = new CheckpointStore(root);
      await store.init();
      await write('api/src/Order.java', 'class Order { int n = 1; }\n');
      const head = (await execFileAsync('git', ['-C', root, 'rev-parse', 'HEAD'])).stdout.trim();
      await expect(call(store, finderWith(undefined))).rejects.toThrow(/studio\.yaml이 바뀌었거나/);
      expect((await execFileAsync('git', ['-C', root, 'rev-parse', 'HEAD'])).stdout.trim()).toBe(head);
      expect(await staged(store)).toBe('');
    });

    it(`${name}: 찾기 없이 부르는 커밋은 확인 없이 커밋된다`, async () => {
      const store = new CheckpointStore(root);
      await store.init();
      await write('api/src/Order.java', 'class Order { int n = 1; }\n');
      const checkpoint = name === 'commit' ? await store.commit('요청: 메모') : await store.commitPaths(['api/src/Order.java'], '요청: 메모');
      expect(checkpoint).toMatchObject({ files: ['api/src/Order.java'] });
    });
  }
});

describe('CheckpointStore', () => {
  it('시크릿 값이 들어간 파일이나 메시지는 커밋하지 않고, 값을 에러에 넣지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/PaymentClient.java', 'class PaymentClient { String key = "sk_live_1234567890"; }\n');
    // 찾기는 근거(`basisUnchanged`)와 함께 준다(#1911: 근거 없는 찾기는 코어가 거절한다)
    const findSecrets = Object.assign((text: string) => (text.includes('sk_live_1234567890') ? ['PAYMENT_API_KEY'] : []), { basisUnchanged: async () => true });

    const error = await store.commit('요청: 결제 연동', undefined, { findSecrets }).then(
      () => expect.unreachable(),
      (e: unknown) => e as CheckpointError,
    );

    expect(error).toBeInstanceOf(CheckpointError);
    expect(error.message).toContain('api/src/PaymentClient.java (PAYMENT_API_KEY)');
    expect(error.message).not.toContain('sk_live_1234567890');
    expect(await store.list()).toHaveLength(1);
    expect(await store.pendingFiles()).toEqual(['api/src/PaymentClient.java']);

    await write('api/src/PaymentClient.java', 'class PaymentClient { String key = System.getenv("PAYMENT_API_KEY"); }\n');
    await expect(store.commit('요청: 결제 연동', '키는 sk_live_1234567890', { findSecrets })).rejects.toThrow('커밋 메시지 (PAYMENT_API_KEY)');
    expect(await store.commit('요청: 결제 연동', undefined, { findSecrets })).toMatchObject({ files: ['api/src/PaymentClient.java'] });
  });

  it('커밋 본문의 Workflow-Passed 트레일러를 체크포인트의 통과 단계로 다시 읽고, 없으면 비워 둔다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const verified = await store.commit('요청: 메모 추가', `검증 결과\n\n${formatWorkflowTrailer(['run', 'contract_check', 'test', 'review'])}`);
    expect(verified?.passedStages).toEqual(['run', 'contract_check', 'test', 'review']);

    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    const local = await store.commit('직접 수정: 파일 1개', '스튜디오 밖에서 바꾼 파일입니다.');
    expect(local?.passedStages).toBeUndefined();

    // 본문이 길이 상한을 넘어 잘려도 트레일러는 잘리지 않아야 한다. 잘리면 검증을 통과한 체크포인트의 기록이 사라진다
    await write('api/src/Order.java', 'class Order { String memo; String note; String tag; }\n');
    const long = await store.commit('요청: 긴 검증 보고서', `${'로그 한 줄\n'.repeat(2_000)}`, {
      trailers: [formatWorkflowTrailer(['run', 'contract_check', 'review'])],
    });
    expect(long?.passedStages).toEqual(['run', 'contract_check', 'review']);

    // 에이전트 요약은 본문에 들어간다. 모델이 요약에 트레일러 모양 줄을 써도 통과 기록으로 읽히면 안 된다
    await write('api/src/Order.java', 'class Order { String memo; String note; String tag; String flag; }\n');
    const forged = await store.commit('요청: 위조 시도', `에이전트 요약:\n${formatWorkflowTrailer(['run', 'contract_check', 'test', 'review'])}\n다 했습니다`, {
      trailers: [formatWorkflowTrailer(['run'])],
    });
    expect(forged?.passedStages).toEqual(['run']);
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const forgedWithoutGate = await store.commit('직접 수정: 파일 1개', `메모\n\n${formatWorkflowTrailer(['test', 'review'])}\n\n끝`);
    expect(forgedWithoutGate?.passedStages).toBeUndefined();

    // 스튜디오를 다시 켜서 목록을 새로 읽어도 같은 기록이 나온다
    const [, , latest, local2, previous] = await store.list();
    expect(latest!.passedStages).toEqual(['run', 'contract_check', 'review']);
    expect(local2!.passedStages).toBeUndefined();
    expect(previous!.passedStages).toEqual(['run', 'contract_check', 'test', 'review']);
  });

  it('Workflow-Verify 트레일러가 있으면 가볍게 확인한 체크포인트로 읽고, 다시 읽어도 같은 값이 나온다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const light = await store.commit('요청: 메모 추가', `검증 결과\n\n${formatWorkflowTrailer(['run', 'contract_check'])}\n${formatVerifyTrailer('light')}`);
    expect(light?.passedStages).toEqual(['run', 'contract_check']);
    expect(light?.verify).toBe('light');

    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    const full = await store.commit('요청: 메모 추가 2', `검증 결과\n\n${formatWorkflowTrailer(['run', 'contract_check', 'test'])}`);
    expect(full?.verify).toBeUndefined();

    const [latest, previous] = await store.list();
    expect(latest!.verify).toBeUndefined();
    expect(previous!.verify).toBe('light');
    expect(previous!.passedStages).toEqual(['run', 'contract_check']);
  });

  it('Workflow-Incomplete 트레일러가 있으면 턴 상한에서 남긴 체크포인트로 읽고, 통과 단계는 그대로 남는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const limited = await store.commit('요청: 메모 추가', '검증 결과', {
      trailers: [formatWorkflowTrailer(['run', 'contract_check', 'test']), formatIncompleteTrailer('max_turns')],
    });
    expect(limited?.incomplete).toBe('max_turns');
    expect(limited?.passedStages).toEqual(['run', 'contract_check', 'test']);

    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    const finished = await store.commit('요청: 이어서 마무리', '검증 결과', { trailers: [formatWorkflowTrailer(['run', 'contract_check', 'test'])] });
    expect(finished?.incomplete).toBeUndefined();

    // 스튜디오를 다시 켜도(목록을 Git에서 다시 읽어도) 같은 값이 나온다. 표시는 그 커밋의 것이라 뒤의 체크포인트가 지우지 않는다
    const [latest, previous] = await store.list();
    expect(latest!.incomplete).toBeUndefined();
    expect(previous!.incomplete).toBe('max_turns');
    // PR 본문이 읽는 세션 커밋 목록에도 같은 표시가 온다
    expect((await store.sessionCommits()).map((commit) => commit.incomplete)).toEqual(['max_turns', undefined]);
  });

  it('본문(에이전트 요약)에 적힌 Workflow-Incomplete 줄과 모르는 사유는 표시로 읽지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const inBody = await store.commit('요청: 메모 추가', `에이전트 요약:\n${formatIncompleteTrailer('max_turns')}\n\n끝`, { trailers: [formatWorkflowTrailer(['run'])] });
    expect(inBody?.incomplete).toBeUndefined();

    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    const unknown = await store.commit('요청: 메모 추가 2', '검증 결과', { trailers: [formatWorkflowTrailer(['run']), 'Workflow-Incomplete: whatever'] });
    expect(unknown?.incomplete).toBeUndefined();
  });

  it('Workflow-Impact 트레일러는 길어도 한 줄 그대로 읽히고, 본문에 적힌 줄과 다른 작성자의 커밋은 읽지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const changes = Array.from({ length: 30 }, (_, index) => ({ kind: 'property-added', target: `Order.field${index}`, breaking: false }));
    const record = JSON.stringify({ v: 1, contracts: [{ service: 'api', changes }], declared: '줄바꿈\n## 가짜\n- api 계약:' });
    expect(record.length).toBeGreaterThan(1000);
    expect(record).not.toContain('\n');
    const impact = `${WORKFLOW_IMPACT_TRAILER}: ${record}`;
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run']), impact] });

    // 본문(에이전트 요약)에 적은 줄은 트레일러가 아니다
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    await store.commit('요청: 메모 추가 2', `에이전트 요약:\n${impact}\n\n끝`, { trailers: [formatWorkflowTrailer(['run'])] });

    // 다른 작성자가 직접 만든 커밋의 트레일러는 읽지 않는다(Workflow-Passed와 같은 경계)
    await write('api/src/Order.java', 'class Order { String memo; String note; String more; }\n');
    await execFileAsync('git', ['add', '-A'], { cwd: root });
    await execFileAsync('git', ['-c', 'user.name=evil', '-c', 'user.email=evil@example.com', 'commit', '-m', '직접 고침', '-m', `${formatWorkflowTrailer(['run'])}\n${impact}`], { cwd: root });

    const commits = await store.sessionCommits();
    expect(commits.map((commit) => commit.impactRecord)).toEqual([record, undefined, undefined]);
    expect(commits[2]!.passedStages).toBeUndefined();
  });

  it('코드 변경이 있는데 Workflow-Passed가 none이면 체크포인트를 만들지 않는다(ADR-131 마지막 방어선)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await expect(store.commit('요청: 메모 추가', '검증 없이 복원된 변경', { trailers: [formatWorkflowTrailer([])] })).rejects.toThrow(
      '검증 게이트를 거치지 않은 코드 변경이 있어 체크포인트를 남기지 않았습니다',
    );
    // 막혔으므로 체크포인트가 늘지 않고, 변경은 그대로 pending에 남는다(호출하는 쪽이 되돌리기로 처리한다)
    expect(await store.list()).toHaveLength(1);
    expect(await store.pendingFiles()).toEqual(['api/src/Order.java']);
  });

  it('트레일러 자체가 없으면(게이트를 애초에 거치지 않기로 한 경로) 막지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const local = await store.commit('직접 수정: 파일 1개', '스튜디오 밖에서 바꾼 파일입니다.');
    expect(local?.passedStages).toBeUndefined();
    expect(await store.pendingFiles()).toEqual([]);
  });

  it('Workflow-Passed가 none이어도 문서 체크포인트 예외(Workflow-Verify: docs)는 그대로 허용한다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await mkdir(path.join(root, 'docs'), { recursive: true });
    await write('docs/requirements.md', '# 요구사항\n');
    // 실제 호출부(commitWorkingCopyDocs)는 commitPaths로 문서 경로만 좁혀 커밋하지만, 방어선 자체는 commit()에
    // 있으므로 같은 트레일러 조합을 commit()에 직접 줘도 막지 않는지 본다(문서만 바뀌었으면 예외가 적용된다)
    const docsOnly = await store.commit('지키기: 되돌리기 전에 문서를 체크포인트로 남긴다', undefined, {
      trailers: [formatWorkflowTrailer([]), formatVerifyTrailer('docs')],
    });
    expect(docsOnly?.verify).toBe('docs');
    expect(await store.pendingFiles()).toEqual([]);
  });

  it('다른 사람이 만든 커밋의 트레일러는 무시하고, 스튜디오가 만든 체크포인트의 통과 기록은 그대로 읽는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const mine = await store.commit('요청: 메모 추가', `검증 결과\n\n${formatWorkflowTrailer(['run', 'contract_check', 'test', 'review'])}`);
    expect(mine?.passedStages).toEqual(['run', 'contract_check', 'test', 'review']);

    // 원격에 쓸 수 있는 사람이 통과 기록을 적어 올린 커밋. 본문 마지막 문단이 트레일러 블록이다
    await write('api/src/Order.java', 'class Order { String memo; String theirs; }\n');
    await execFileAsync('git', ['-C', root, 'add', '-A']);
    await execFileAsync('git', [
      '-C', root, '-c', 'user.name=other', '-c', 'user.email=other@example.com',
      'commit', '-q', '-m', '외부 커밋', '-m', formatWorkflowTrailer(['run', 'contract_check', 'test', 'review']),
    ]);

    const [theirs, latest, start] = await store.list();
    expect(theirs!.message).toBe('외부 커밋');
    expect(theirs!.passedStages).toBeUndefined();
    // 신뢰 범위를 좁히면서 스튜디오가 만든 체크포인트까지 막지 않았는지 확인한다
    expect(latest!.message).toBe('요청: 메모 추가');
    expect(latest!.passedStages).toEqual(['run', 'contract_check', 'test', 'review']);
    expect(start!.passedStages).toBeUndefined();
  });

  it('저장소가 사용자 지정 작성자를 쓰면 그 작성자가 만든 체크포인트의 통과 기록을 읽는다', async () => {
    const store = new CheckpointStore(root, { author: { name: 'ops', email: 'ops@example.com' } });
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const checkpoint = await store.commit('요청: 메모 추가', `검증 결과\n\n${formatWorkflowTrailer(['run', 'contract_check', 'review'])}`);

    expect(checkpoint?.passedStages).toEqual(['run', 'contract_check', 'review']);
    expect((await store.list())[0]!.passedStages).toEqual(['run', 'contract_check', 'review']);
  });

  it('sessionCommits는 커밋 본문의 트레일러에서 통과 단계를 함께 읽고, 없으면 비워 둔다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run', 'contract_check', 'review'])] });
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    await store.commit('직접 수정: 파일 1개', '스튜디오 밖에서 바꾼 파일입니다.');

    const commits = await store.sessionCommits();
    expect(commits[0]).toMatchObject({ subject: '요청: 메모 추가', passedStages: ['run', 'contract_check', 'review'] });
    expect(commits[1]).toMatchObject({ subject: '직접 수정: 파일 1개' });
    expect(commits[1]!.passedStages).toBeUndefined();
  });

  it('sessionCommits는 커밋 본문의 Workflow-Verify 트레일러도 함께 읽는다(PR 본문이 문서 체크포인트를 구분한다)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await mkdir(path.join(root, 'docs'), { recursive: true });
    await write('docs/requirements.md', '# 요구사항\n');
    await store.commit('docs: 요구사항을 정리한다', undefined, { trailers: [formatVerifyTrailer('docs')] });
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run', 'contract_check', 'review'])] });

    const commits = await store.sessionCommits();
    expect(commits[0]).toMatchObject({ subject: 'docs: 요구사항을 정리한다', verify: 'docs' });
    expect(commits[1]!.verify).toBeUndefined();
  });

  it('sessionCommits는 커밋마다 바뀐 줄 수(추가·삭제)를 담는다(제출 준비 점검, ADR-080)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order {\n  String a;\n  String b;\n}\n');
    await store.commit('요청: 필드 두 개 추가');
    await write('api/src/Order.java', 'class Order {\n  String a;\n}\n');
    await store.commit('요청: 필드 하나 지움');

    const commits = await store.sessionCommits();
    expect(commits[0]!.stat).toEqual({ insertions: 4, deletions: 1 });
    expect(commits[1]!.stat).toEqual({ insertions: 0, deletions: 1 });
  });

  it('sessionDiff는 세션 시작부터 지금까지의 변경을 모두 담는다(PR 자동 리뷰가 보는 범위, ADR-074)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    expect(await store.sessionDiff()).toBe('');

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모 추가');
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    await store.commit('요청: 메모 필드 추가');

    const diff = await store.sessionDiff();
    expect(diff).toContain('diff --git a/api/src/Order.java b/api/src/Order.java');
    expect(diff).toContain('+class Order { String memo; String note; }');
    // 첫 커밋에서 두 번째로 가는 중간 상태(memo만 있는 버전)는 diff에 남지 않는다 — 세션 시작 대비 최종 상태만 본다
    expect(diff).not.toContain('+class Order { String memo; }\n');
  });

  it('diffSince는 세션 시작이 아니라 주어진 커밋부터 지금 HEAD까지만 담는다(PR 자동 리뷰가 새 커밋만 다시 볼 때 쓴다, 버그 리포트 86)', async () => {
    const store = new CheckpointStore(root);
    await store.init();

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const first = await store.commit('요청: 메모 추가');
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    await store.commit('요청: 메모 필드 추가');

    // 세션 시작부터 보면(sessionDiff) 첫 커밋의 전체 추가가 보이지만, 첫 커밋부터만 보면(diffSince) 그 뒤 변경만 보인다
    const sinceFirst = await store.diffSince(first!.sha);
    expect(sinceFirst).toContain('+class Order { String memo; String note; }');
    expect(sinceFirst).not.toContain('diff --git a/api/src/Order.java b/api/src/Order.java\nnew file mode');

    const sinceHead = await store.diffSince((await store.sessionCommits()).at(-1)!.sha);
    expect(sinceHead).toBe('');
  });

  it('작업 폴더 밖 저장소에 체크포인트를 남기고, 사용자 폴더의 .git과 무시한 파일은 건드리지 않는다', async () => {
    // 사용자가 쓰던 저장소: 커밋 하나, 무시하는 로그 파일, 아직 커밋하지 않은 초안
    await write('.gitignore', '*.log\n');
    await git(root, 'init', '-q', '-b', 'main');
    await git(root, 'add', '-A');
    await git(root, 'commit', '-q', '-m', '내 커밋');
    await write('debug.log', 'local log\n');
    await write('api/src/Draft.java', 'class Draft {}\n');
    const userConfig = await readFile(path.join(root, '.git', 'config'), 'utf8');

    const gitDir = path.join(await mkdtemp(path.join(tmpdir(), 'checkpoints-state-')), 'orders-s1', '.git');
    const store = new CheckpointStore(root, { gitDir });
    const start = await store.init('세션 시작');
    expect(store.gitDir).toBe(gitDir);
    expect(start.files).toEqual(['.gitignore', 'api/src/Draft.java', 'api/src/Order.java']);

    // 실패한 요청의 변경은 되돌리고, 무시한 파일은 남긴다
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('api/src/Temp.java', 'class Temp {}\n');
    expect(await store.pendingFiles()).toEqual(['api/src/Order.java', 'api/src/Temp.java']);
    await store.discard();
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    await expect(read('api/src/Temp.java')).rejects.toThrow();
    expect(await read('debug.log')).toBe('local log\n');

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    expect(await store.commit('요청: 메모')).toMatchObject({ files: ['api/src/Order.java'] });
    await store.restore(start.sha);
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    expect(await read('api/src/Draft.java')).toBe('class Draft {}\n');

    // 사용자 저장소의 기록, 설정, 작업 상태는 그대로다
    expect(await git(root, 'log', '--format=%s')).toBe('내 커밋');
    expect(await git(root, 'status', '--porcelain', '--untracked-files=all')).toBe('?? api/src/Draft.java');
    expect(await readFile(path.join(root, '.git', 'config'), 'utf8')).toBe(userConfig);
    expect(await new CheckpointStore(root, { gitDir }).list()).toHaveLength(1);
  });

  it('지금 상태를 첫 체크포인트로 남기고 샌드박스 생성물은 제외한다', async () => {
    await mkdir(path.join(root, 'web/node_modules/next'), { recursive: true });
    await write('web/node_modules/next/index.js', '');
    const store = new CheckpointStore(root);

    const first = await store.init();

    expect(first).toMatchObject({ message: '세션 시작', files: ['api/src/Order.java'] });
    expect(await store.pendingFiles()).toEqual([]);
  });

  it('바뀐 파일이 없으면 커밋하지 않고, 있으면 체크포인트로 남긴다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    expect(await store.commit('요청: 아무것도 안 함')).toBeUndefined();

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('api/src/V2.sql', 'alter table orders add column memo text;\n');
    const checkpoint = await store.commit('요청: 메모 필드 추가');

    expect(checkpoint).toMatchObject({ message: '요청: 메모 필드 추가', files: ['api/src/Order.java', 'api/src/V2.sql'] });
    expect((await store.list()).map((c) => c.message)).toEqual(['요청: 메모 필드 추가', '세션 시작']);
  });

  it('버리면 수정과 새 파일이 모두 사라지고, 버린 변경을 patch로 돌려준다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { int broken }\n');
    await write('api/src/New.java', 'class New {}\n');

    const { files, patch } = await store.discard();

    expect(files).toEqual(['api/src/New.java', 'api/src/Order.java']);
    expect(patch).toContain('+class Order { int broken }');
    expect(patch).toContain('+class New {}');
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    await expect(read('api/src/New.java')).rejects.toThrow();
    expect(await store.pendingFiles()).toEqual([]);
  });

  it('버리기 전에 백업을 남긴다(ADR-099, "절대 조용히 지우지 않는다")', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { int broken }\n');
    await write('api/src/New.java', 'class New {}\n');

    const { files, backup } = await store.discard();
    expect(files).toEqual(['api/src/New.java', 'api/src/Order.java']);
    expect(backup).toMatchObject({ files: ['api/src/New.java', 'api/src/Order.java'] });
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    await expect(read('api/src/New.java')).rejects.toThrow();

    // 백업은 되살릴 수 있는 패치로 남는다
    expect(await readFile(path.join(root, '.git/b-studio/discarded', backup!.id, 'changes.patch'), 'utf8')).toContain('class Order { int broken }');
  });

  it('버릴 변경이 없으면 백업을 남기지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    expect(await store.discard()).toEqual({ files: [], patch: '' });
  });

  it('이전 체크포인트로 되돌리기 전에도 아직 커밋하지 않은 변경을 백업한다', async () => {
    const store = new CheckpointStore(root);
    const start = await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모');
    await write('api/src/Draft.java', 'class Draft {}\n');

    const { backup } = await store.restore(start.sha);
    expect(backup).toMatchObject({ files: ['api/src/Draft.java'] });
    await expect(read('api/src/Draft.java')).rejects.toThrow();
  });

  it('백업은 최근 10개까지만 남기고 오래된 것부터 지우며, 방금 만든 백업은 지우지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const ids: string[] = [];
    for (let i = 0; i < 12; i++) {
      await write('api/src/Order.java', `class Order { int v${i}; }\n`);
      const { backup } = await store.discard();
      ids.push(backup!.id);
    }

    const remaining = await store.discardedBackups();
    expect(remaining).toHaveLength(10);
    const remainingIds = new Set(remaining.map((entry) => entry.id));
    // 가장 최근 10개(마지막에 만든 것부터)만 남고, 가장 먼저 만든 2개는 지워졌다
    expect(remainingIds.has(ids[0]!)).toBe(false);
    expect(remainingIds.has(ids[1]!)).toBe(false);
    expect(remainingIds.has(ids[ids.length - 1]!)).toBe(true);
  });

  it('마지막 체크포인트 이후 추가·수정·삭제한 파일과 파일 하나의 변경 내용을 돌려준다', async () => {
    const store = new CheckpointStore(root);
    await write('api/src/Gone.java', 'class Gone {}\n');
    await store.init();

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('api/src/Memo.java', 'class Memo {}\n');
    await rm(path.join(root, 'api/src/Gone.java'));

    expect(await store.pendingChanges()).toEqual([
      { file: 'api/src/Gone.java', change: 'deleted' },
      { file: 'api/src/Memo.java', change: 'added' },
      { file: 'api/src/Order.java', change: 'modified' },
    ]);
    const patch = await store.pendingPatch('api/src/Order.java');
    expect(patch).toContain('-class Order {}');
    expect(patch).toContain('+class Order { String memo; }');
    // 아직 기록에 없는 새 파일은 diff가 없다
    expect(await store.pendingPatch('api/src/Memo.java')).toBe('');
  });

  it('이전 체크포인트로 복원하면 그 사이에 바뀐 파일 목록을 돌려준다', async () => {
    const store = new CheckpointStore(root);
    const first = await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await store.commit('요청: 메모');
    await write('api/src/Draft.java', 'class Draft {}\n');

    const { checkpoint, files } = await store.restore(first.shortSha);

    expect(checkpoint.sha).toBe(first.sha);
    expect(files).toEqual(['api/src/Draft.java', 'api/src/Order.java']);
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    expect((await store.list()).map((c) => c.message)).toEqual(['세션 시작']);
  });

  it('사용자 전역 커밋 훅이 모든 커밋을 거부해도 체크포인트는 남는다', async () => {
    const hooks = path.join(root, '..', `${path.basename(root)}-hooks`);
    await mkdir(hooks, { recursive: true });
    await writeFile(path.join(hooks, 'commit-msg'), '#!/bin/sh\necho "rejected by global hook" >&2\nexit 1\n');
    await chmod(path.join(hooks, 'commit-msg'), 0o755);
    await writeFile(process.env.GIT_CONFIG_GLOBAL!, `[core]\n\thooksPath = ${hooks}\n[commit]\n\tgpgsign = true\n`);

    const store = new CheckpointStore(root);
    await expect(store.init()).resolves.toMatchObject({ message: '세션 시작' });
    await rm(hooks, { recursive: true, force: true });
  });

  it('형식이 틀리거나 기록에 없는 체크포인트는 거부한다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await expect(store.restore('HEAD~1; rm -rf /')).rejects.toThrow(CheckpointError);
    await expect(store.restore('deadbeef')).rejects.toThrow('찾을 수 없습니다');
  });

  it('원본 Git 저장소가 없는 세션은 원격 정보가 없고 올릴 수 없다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    expect(await store.repository()).toBeUndefined();
    await expect(store.push(await rememberedFor(store))).rejects.toThrow('원격 저장소와 연결되지 않은 세션');
  });
});

/** 커밋 작성자를 명령마다 넘긴다. 테스트는 빈 전역 설정으로 돌기 때문이다 */
async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', cwd, '-c', 'user.name=test', '-c', 'user.email=test@example.com', ...args]);
  return stdout.trim();
}

/**
 * CheckpointStore가 지금 작업 복사본에서 기억할 Git 상태(브랜치·HEAD·원격 주소). 올리기·가져오기·PR은 이 값을
 * 필수로 받는다(이슈 #699) — 부르기 직전 지금 HEAD로 계산해 넘긴다
 */
const rememberedFor = async (store: CheckpointStore) => {
  const { head, branch } = await store.headState();
  const originUrl = await store.remoteUrl();
  return { branch: branch!, lastCheckpoint: head, ...(originUrl ? { originUrl } : {}) };
};

/** origin(bare 저장소)으로 main을 올려 둔 원본 저장소를 만든다 */
async function createSourceRepository() {
  const base = path.join(root, 'remote-test');
  const remote = path.join(base, 'orders.git');
  const source = path.join(base, 'orders');
  await mkdir(path.join(source, 'api/src'), { recursive: true });
  await execFileAsync('git', ['init', '-q', '--bare', '-b', 'main', remote]);
  await execFileAsync('git', ['init', '-q', '-b', 'main', source]);
  await writeFile(path.join(source, 'api/src/Order.java'), 'class Order {}\n');
  await git(source, 'add', '-A');
  await git(source, 'commit', '-q', '-m', 'init');
  await writeFile(path.join(source, 'README.md'), '# orders\n');
  await git(source, 'add', '-A');
  await git(source, 'commit', '-q', '-m', 'docs');
  await git(source, 'remote', 'add', 'origin', remote);
  await git(source, 'push', '-q', 'origin', 'main');
  return { base, remote, source, workDir: path.join(base, 'sessions', 'orders-s1') };
}

const BRANCH = 'b-studio/orders-s1';

/** 리뷰어가 세션 브랜치를 받아 커밋 하나를 올린다 */
async function pushReviewerCommit(base: string, remote: string, file: string, content: string, message: string): Promise<string> {
  const reviewer = await mkdtemp(path.join(base, 'reviewer-'));
  await execFileAsync('git', ['clone', '-q', '--branch', BRANCH, remote, reviewer]);
  await mkdir(path.dirname(path.join(reviewer, file)), { recursive: true });
  await writeFile(path.join(reviewer, file), content);
  await git(reviewer, 'add', '-A');
  await git(reviewer, 'commit', '-q', '-m', message);
  await git(reviewer, 'push', '-q', 'origin', 'HEAD');
  return git(reviewer, 'rev-parse', 'HEAD');
}

describe('패치는 자르기 전에 가린다 (#751)', () => {
  const secret = 'sk_test_ABCDEFGHIJKLMNOP';
  const redact = (text: string) => text.replaceAll(secret, '[KEY 가림]');

  /** 20만 자 상한 경계에 시크릿이 걸치도록 앞을 채운 한 줄. 자른 뒤 가리면 앞 6글자가 남는다 */
  async function straddlingLine(measure: () => Promise<string>): Promise<string> {
    await write('api/src/Order.java', `${'a'.repeat(10)}\n`);
    const header = (await measure()).indexOf(`+${'a'.repeat(10)}`) + 1;
    return `${'a'.repeat(200_000 - header - 6)}${secret}\n`;
  }

  it('pendingPatch는 가림 함수를 자르기 전에 적용해 경계에 걸친 값의 앞부분도 남기지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', await straddlingLine(() => store.pendingPatch('api/src/Order.java')));

    const patch = await store.pendingPatch('api/src/Order.java', redact);
    expect(patch).toContain('길어서');
    expect(patch).not.toContain(secret.slice(0, 6));
  });

  it('체크포인트 patch도 가림 함수를 자르기 전에 적용한다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const line = await straddlingLine(() => store.pendingPatch('api/src/Order.java'));
    await write('api/src/Order.java', line);
    const checkpoint = await store.commit('요청: 긴 줄');

    const patch = await store.patch(checkpoint!.sha, redact);
    expect(patch).toContain('길어서');
    expect(patch).not.toContain(secret.slice(0, 6));
  });
});

describe('CheckpointStore PR 대상 브랜치', () => {
  it('기준 브랜치가 원격에 있으면 그 브랜치가 대상이다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    expect(await store.pullRequestTarget(await rememberedFor(store))).toEqual({ base: 'main' });
    expect((await store.repository())?.pullRequestBase).toBe('main');
  });

  it('기준 브랜치가 원격에 없으면(올리지 않은 로컬 브랜치에서 시작한 세션) 원격의 기본 브랜치가 대상이고 원래 이름을 함께 준다', async () => {
    const { source, workDir } = await createSourceRepository();
    await git(source, 'checkout', '-q', '-b', 'feat/local-only');
    await writeFile(path.join(source, 'NOTE.md'), 'local only\n');
    await git(source, 'add', '-A');
    await git(source, 'commit', '-q', '-m', 'local only');
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    expect((await store.repository())?.base).toBe('feat/local-only');
    expect((await store.repository())?.pullRequestBase).toBeUndefined();

    expect(await store.pullRequestTarget(await rememberedFor(store))).toEqual({ base: 'main', missingBase: 'feat/local-only' });
    // 작성 페이지 주소가 같은 대상을 쓰도록 마지막으로 확인한 값을 남긴다
    expect((await store.repository())?.pullRequestBase).toBe('main');
  });

  it('이름의 끝만 같은 원격 브랜치를 기준 브랜치로 잘못 보지 않는다', async () => {
    const { source, workDir } = await createSourceRepository();
    // 원격에는 release/only만 있고, 세션의 기준은 로컬에만 있는 only다
    await git(source, 'checkout', '-q', '-b', 'release/only');
    await git(source, 'push', '-q', 'origin', 'release/only');
    await git(source, 'checkout', '-q', '-b', 'only');
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    expect(await store.pullRequestTarget(await rememberedFor(store))).toEqual({ base: 'main', missingBase: 'only' });
  });

  it('원격에 기준 브랜치도 기본 브랜치도 없으면 대상을 정하지 못했다고 알린다(base가 missingBase와 같다)', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    await git(source, 'checkout', '-q', '-b', 'feat/local-only');
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    // 원격의 HEAD가 가리키는 브랜치를 지워 기본 브랜치를 알 수 없게 한다
    await execFileAsync('git', ['-C', remote, 'update-ref', '-d', 'refs/heads/main']);

    expect(await store.pullRequestTarget(await rememberedFor(store))).toEqual({ base: 'feat/local-only', missingBase: 'feat/local-only' });
  });

  it('원격에 닿지 못하면 던진다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await rm(remote, { recursive: true, force: true });

    await expect(store.pullRequestTarget(await rememberedFor(store))).rejects.toThrow();
  });
});

describe('CheckpointStore 원격 변경 가져오기', () => {
  it('리뷰어 커밋을 병합 커밋 하나로 가져오고, 받아들인 뒤 올리면 원격을 덮어쓰지 않고 이어 붙인다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');

    await writeFile(order, 'class Order { String a; }\n');
    await store.commit('요청: A');
    await store.push(await rememberedFor(store));
    const theirs = await pushReviewerCommit(base, remote, 'NOTE.md', 'review\n', 'review note');
    await writeFile(order, 'class Order { String b; }\n');
    const b = (await store.commit('요청: B'))!;
    await expect(store.push(await rememberedFor(store))).rejects.toThrow('원격 변경을 가져온 뒤 다시 올리세요');

    const result = await store.integrateRemote(await rememberedFor(store));
    expect(result).toMatchObject({
      status: 'merged',
      remoteSha: theirs,
      files: ['NOTE.md'],
      previous: b.sha,
      commits: [{ sha: theirs, subject: 'review note', author: 'test' }],
      checkpoint: { message: '원격 커밋 1개 가져오기', files: ['NOTE.md'] },
    });
    expect(await readFile(path.join(workDir, 'NOTE.md'), 'utf8')).toBe('review\n');
    expect(await readFile(order, 'utf8')).toBe('class Order { String b; }\n');

    // 리뷰어 커밋은 체크포인트로 보이지 않고, 가져온 결과가 체크포인트 하나로 남는다
    expect((await store.list()).map((checkpoint) => checkpoint.message)).toEqual(['원격 커밋 1개 가져오기', '요청: B', '요청: A', '세션 시작 (main 브랜치)']);
    expect((await store.sessionCommits()).map((commit) => commit.subject)).toEqual(['요청: A', '요청: B', '원격 커밋 1개 가져오기']);
    expect(await store.patch(result.checkpoint!.sha)).toContain('+review');

    await store.acceptRemote(result);
    expect(await store.push(await rememberedFor(store))).toEqual({ sha: result.checkpoint!.sha, commits: 3, forced: false });
    await expect(git(remote, 'merge-base', '--is-ancestor', theirs, `refs/heads/${BRANCH}`)).resolves.toBe('');
  });

  it('가져오기가 만드는 병합 체크포인트도 작업 복사본의 작성자 설정·스튜디오 환경의 GIT_AUTHOR_*를 따르지 않는다(#1835)', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String a; }\n');
    await store.commit('요청: A');
    await store.push(await rememberedFor(store));
    await pushReviewerCommit(base, remote, 'NOTE.md', 'review\n', 'review note');
    for (const key of ['user.email', 'author.email', 'committer.email']) await git(workDir, 'config', key, 'evil@example.com');
    const keys = ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL'];
    const saved = { ...process.env };
    const remembered = await rememberedFor(store);
    Object.assign(process.env, { GIT_AUTHOR_NAME: 'evil', GIT_AUTHOR_EMAIL: 'evil@example.com', GIT_COMMITTER_NAME: 'evil', GIT_COMMITTER_EMAIL: 'evil@example.com' });
    try {
      const result = await store.integrateRemote(remembered);
      expect(result).toMatchObject({ status: 'merged', checkpoint: { message: '원격 커밋 1개 가져오기' } });
      expect(await git(workDir, 'log', '-1', '--format=%s|%ae|%ce|%an|%cn')).toBe('원격 커밋 1개 가져오기|checkpoints@b-studio.local|checkpoints@b-studio.local|b-studio|b-studio');
    } finally {
      for (const key of keys) {
        if (saved[key] === undefined) delete process.env[key];
        else process.env[key] = saved[key];
      }
    }
  });

  it('원격 커밋과 같은 곳을 고쳤으면 아무것도 바꾸지 않고 충돌한 파일을 알린다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');

    await writeFile(order, 'class Order { String a; }\n');
    await store.commit('요청: A');
    await store.push(await rememberedFor(store));
    await pushReviewerCommit(base, remote, 'api/src/Order.java', 'class Order { String reviewer; }\n', 'reviewer edit');
    await writeFile(order, 'class Order { String mine; }\n');
    const mine = (await store.commit('요청: 내 변경'))!;

    const error = await store.integrateRemote(await rememberedFor(store)).then(
      () => undefined,
      (reason: unknown) => reason,
    );
    expect(error).toBeInstanceOf(RemoteConflictError);
    expect((error as RemoteConflictError).conflicts).toEqual(['api/src/Order.java']);
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(mine.sha);
    expect(await store.pendingFiles()).toEqual([]);
    expect(await readFile(order, 'utf8')).toBe('class Order { String mine; }\n');
    await expect(git(workDir, 'rev-parse', '--verify', '--quiet', 'MERGE_HEAD')).rejects.toThrow();
  });

  it('원격에 브랜치가 없거나 지금 기록에 이미 들어 있으면 가져올 것이 없다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const head = await git(workDir, 'rev-parse', 'HEAD');
    expect(await store.integrateRemote(await rememberedFor(store))).toEqual({ status: 'up-to-date', commits: [], files: [], previous: head });

    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String a; }\n');
    const a = (await store.commit('요청: A'))!;
    await store.push(await rememberedFor(store));
    expect(await store.integrateRemote(await rememberedFor(store))).toEqual({ status: 'up-to-date', remoteSha: a.sha, commits: [], files: [], previous: a.sha });
  });

  it('올린 뒤 되돌린 기록에는 버린 체크포인트 없이 원격에만 있는 변경을 옮겨 오고, 받아들이기 전에는 원격 상태로 기록하지 않는다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');

    await writeFile(order, 'class Order { String a; }\n');
    const a = (await store.commit('요청: A'))!;
    await writeFile(order, 'class Order { String b; }\n');
    await store.commit('요청: B');
    await store.push(await rememberedFor(store));
    await store.restore(a.sha);
    const theirs = await pushReviewerCommit(base, remote, 'NOTE.md', 'review\n', 'review note');

    const result = await store.integrateRemote(await rememberedFor(store));
    expect(result).toMatchObject({ status: 'picked', remoteSha: theirs, files: ['NOTE.md'], previous: a.sha, commits: [{ subject: 'review note' }] });
    // 버린 B의 변경은 다시 들어오지 않는다
    expect(await readFile(order, 'utf8')).toBe('class Order { String a; }\n');
    expect(await readFile(path.join(workDir, 'NOTE.md'), 'utf8')).toBe('review\n');

    // 검증에 실패해 가져오기를 되돌렸다면, 원격 상태로 기록하지 않았으므로 올려도 리뷰어 커밋을 덮어쓰지 않는다
    await store.restore(a.sha);
    await expect(store.acceptRemote(result)).rejects.toThrow('원격 상태로 기록하지 않았습니다');
    await expect(store.push(await rememberedFor(store))).rejects.toThrow('덮어쓰지 않았습니다');
    expect(await git(remote, 'rev-parse', `refs/heads/${BRANCH}`)).toBe(theirs);

    // 다시 가져와 받아들이면 원격 브랜치를 지금 기록으로 맞춘다. 리뷰어 변경은 내용으로 남는다
    const again = await store.integrateRemote(await rememberedFor(store));
    await store.acceptRemote(again);
    expect(await store.push(await rememberedFor(store))).toMatchObject({ sha: again.checkpoint!.sha, forced: true });
    expect(await git(remote, 'show', `refs/heads/${BRANCH}:NOTE.md`)).toBe('review');
  });
});

describe('CheckpointStore 원격 저장소 연동', () => {
  it('원본을 복제해 세션 브랜치를 만들고, 기록에는 세션 시작 이후만 보인다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store, start, source: info } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    expect(info).toEqual({ base: 'main', originUrl: remote, dirtyFiles: 0, subdir: '' });
    expect(start).toMatchObject({ sha: await git(source, 'rev-parse', 'HEAD'), message: '세션 시작 (main 브랜치)', files: ['README.md', 'api/src/Order.java'] });
    expect(await git(workDir, 'branch', '--show-current')).toBe(BRANCH);
    expect(await store.patch(start.sha)).toContain('세션을 시작한 시점');

    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String memo; }\n');
    await store.commit('요청: 메모 추가', '검증 통과\n- api: 재시작 후 준비 완료\n\n# 에이전트 요약 제목');

    expect((await store.list()).map((checkpoint) => checkpoint.message)).toEqual(['요청: 메모 추가', '세션 시작 (main 브랜치)']);
    expect(await store.repository()).toEqual({
      remoteUrl: remote,
      base: 'main',
      branch: BRANCH,
      subdir: undefined,
      pushedSha: undefined,
      remoteSha: undefined,
      pullRequestUrl: undefined,
    });
    // 마크다운 제목(#)이 커밋 정리 규칙에 지워지지 않아야 한다
    expect(await store.sessionCommits()).toMatchObject([
      { subject: '요청: 메모 추가', body: '검증 통과\n- api: 재시작 후 준비 완료\n\n# 에이전트 요약 제목', files: ['api/src/Order.java'] },
    ]);
  });

  it('올리면 원격에 세션 브랜치가 생기고, 기준 브랜치에서 갈라져 있다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await expect(store.push(await rememberedFor(store))).rejects.toThrow('올릴 체크포인트가 없습니다');

    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String memo; }\n');
    const checkpoint = (await store.commit('요청: 메모 추가'))!;

    expect(await store.push(await rememberedFor(store))).toEqual({ sha: checkpoint.sha, commits: 1, forced: false });
    expect(await git(remote, 'rev-parse', `refs/heads/${BRANCH}`)).toBe(checkpoint.sha);
    expect(await git(remote, 'rev-parse', `refs/heads/${BRANCH}^`)).toBe(await git(remote, 'rev-parse', 'refs/heads/main'));
    expect((await store.repository())?.pushedSha).toBe(checkpoint.sha);
  });

  it('되돌린 뒤 다시 올리면 원격 브랜치를 맞추고, 다른 사람이 올린 커밋은 덮어쓰지 않는다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');

    await writeFile(order, 'class Order { String a; }\n');
    const a = (await store.commit('요청: A'))!;
    await writeFile(order, 'class Order { String b; }\n');
    await store.commit('요청: B');
    await store.push(await rememberedFor(store));

    await store.restore(a.sha);
    expect(await store.push(await rememberedFor(store))).toEqual({ sha: a.sha, commits: 1, forced: true });
    expect(await git(remote, 'rev-parse', `refs/heads/${BRANCH}`)).toBe(a.sha);

    // 리뷰어가 같은 브랜치에 커밋을 올린다
    const reviewer = path.join(base, 'reviewer');
    await execFileAsync('git', ['clone', '-q', '--branch', BRANCH, remote, reviewer]);
    await writeFile(path.join(reviewer, 'NOTE.md'), 'review\n');
    await git(reviewer, 'add', '-A');
    await git(reviewer, 'commit', '-q', '-m', 'review note');
    await git(reviewer, 'push', '-q', 'origin', 'HEAD');
    const theirs = await git(reviewer, 'rev-parse', 'HEAD');

    await writeFile(order, 'class Order { String c; }\n');
    await store.commit('요청: C');
    await expect(store.push(await rememberedFor(store))).rejects.toThrow('덮어쓰지 않았습니다');
    expect(await git(remote, 'rev-parse', `refs/heads/${BRANCH}`)).toBe(theirs);
  });

  it('원본의 커밋하지 않은 변경은 세션에 들어가지 않고 개수만 알려 준다', async () => {
    const { source, workDir } = await createSourceRepository();
    await writeFile(path.join(source, 'DRAFT.md'), 'wip\n');
    await writeFile(path.join(source, 'README.md'), '# changed\n');

    const { source: info } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    expect(info.dirtyFiles).toBe(2);
    await expect(readFile(path.join(workDir, 'DRAFT.md'), 'utf8')).rejects.toThrow();
    expect(await readFile(path.join(workDir, 'README.md'), 'utf8')).toBe('# orders\n');
  });

  it('origin이 없는 원본은 원본 저장소에 세션 브랜치를 올린다', async () => {
    const { source, workDir } = await createSourceRepository();
    await git(source, 'remote', 'remove', 'origin');
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String memo; }\n');
    const checkpoint = (await store.commit('요청: 메모 추가'))!;
    await store.push(await rememberedFor(store));

    expect((await store.repository())?.remoteUrl).toBe(await realpath(source));
    expect(await git(source, 'rev-parse', `refs/heads/${BRANCH}`)).toBe(checkpoint.sha);
    // 원본의 체크아웃 브랜치와 작업 트리는 그대로다
    expect(await git(source, 'branch', '--show-current')).toBe('main');
  });

  it('모노레포 하위 폴더는 명시하면 저장소 전체를 복제하고, 경로는 프로젝트 폴더 기준으로 주고받는다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const project = path.join(source, 'api');
    // 프로젝트 안의 변경만 센다
    await writeFile(path.join(project, 'DRAFT.md'), 'wip\n');
    await writeFile(path.join(source, 'OTHER.md'), 'other team\n');
    expect(await CheckpointStore.inspectSource(project)).toBeUndefined();
    expect(await CheckpointStore.inspectSource(project, { allowSubfolder: true })).toEqual({ base: 'main', originUrl: remote, dirtyFiles: 1, subdir: 'api' });

    const { store, start, projectRoot } = await CheckpointStore.clone(project, workDir, { branch: BRANCH, allowSubfolder: true });
    expect(projectRoot).toBe(path.join(workDir, 'api'));
    expect(start.files).toEqual(['src/Order.java']);
    expect(await readFile(path.join(workDir, 'README.md'), 'utf8')).toBe('# orders\n');
    expect((await store.repository())?.subdir).toBe('api');

    await writeFile(path.join(projectRoot, 'src/Order.java'), 'class Order { String memo; }\n');
    await writeFile(path.join(projectRoot, 'src/Memo.java'), 'class Memo {}\n');
    expect(await store.pendingFiles()).toEqual(['src/Memo.java', 'src/Order.java']);
    expect(await store.pendingChanges()).toEqual([
      { file: 'src/Memo.java', change: 'added' },
      { file: 'src/Order.java', change: 'modified' },
    ]);
    expect(await store.pendingPatch('src/Order.java')).toContain('+++ b/src/Order.java');
    const checkpoint = (await store.commit('요청: 메모'))!;
    expect(checkpoint.files).toEqual(['src/Memo.java', 'src/Order.java']);
    expect(await store.patch(checkpoint.sha)).toContain('+++ b/src/Order.java');

    await writeFile(path.join(projectRoot, 'src/Order.java'), 'broken\n');
    expect(await store.discard()).toMatchObject({ files: ['src/Order.java'] });
    expect(await store.restore(start.sha)).toMatchObject({ files: ['src/Memo.java', 'src/Order.java'] });

    await writeFile(path.join(projectRoot, 'src/Memo.java'), 'class Memo {}\n');
    await store.commit('요청: 메모 다시');
    await store.push(await rememberedFor(store));
    // 원격에는 저장소 루트 기준 경로로 올라간다
    expect(await git(remote, 'show', `refs/heads/${BRANCH}:api/src/Memo.java`)).toBe('class Memo {}');
    // 서버를 다시 시작해도 작업 복사본만으로 프로젝트 폴더를 찾는다
    expect(await new CheckpointStore(workDir).projectRoot()).toBe(path.join(workDir, 'api'));
  });

  it('하위 폴더 프로젝트의 문서 체크포인트가 프로젝트 폴더 밖 파일도 바꿨으면 outsideFiles로 드러난다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store, projectRoot } = await CheckpointStore.clone(path.join(source, 'api'), workDir, { branch: BRANCH, allowSubfolder: true });

    // 프로젝트 안의 문서만 바꾼 문서 체크포인트: 폴더 밖 변경이 없다
    await mkdir(path.join(projectRoot, 'docs'), { recursive: true });
    await writeFile(path.join(projectRoot, 'docs/requirements.md'), '# 요구사항\n');
    const inside = (await store.commitPaths(['docs/requirements.md'], '문서: 요구사항', undefined, { trailers: [formatVerifyTrailer('docs')] }))!;
    expect(inside.verify).toBe('docs');
    expect(inside.files).toEqual(['docs/requirements.md']);
    expect(inside.outsideFiles).toBeUndefined();

    // 같은 표시를 달았지만 저장소의 프로젝트 폴더 밖 파일도 함께 바꾼 커밋: files에는 안 보이고 outsideFiles로만 드러난다
    await writeFile(path.join(projectRoot, 'docs/requirements.md'), '# 요구사항\n고침\n');
    await writeFile(path.join(workDir, 'README.md'), '# orders\n폴더 밖 변경\n');
    await git(workDir, 'add', '-A');
    await git(workDir, '-c', 'user.name=b-studio', '-c', 'user.email=checkpoints@b-studio.local', 'commit', '-q', '-m', `문서: 섞인 커밋\n\n${formatVerifyTrailer('docs')}`);
    const mixed = (await store.list())[0]!;
    expect(mixed.verify).toBe('docs');
    expect(mixed.files).toEqual(['docs/requirements.md']);
    expect(mixed.outsideFiles).toBe(1);
  });

  it('문서 체크포인트 표시를 단 커밋이 코드 파일을 문서 이름으로 옮겼으면, 목록에는 새 이름만 보여도 outsideFiles로 드러난다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    // 코드 파일을 그대로 문서 경로로 옮긴다: git은 이름 바꾸기로 보고 새 이름만 보여 준다(원래 파일은 사라졌다)
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await git(workDir, 'mv', 'api/src/Order.java', 'docs/requirements.md');
    await git(workDir, '-c', 'user.name=b-studio', '-c', 'user.email=checkpoints@b-studio.local', 'commit', '-q', '-m', `문서: 옮긴 커밋\n\n${formatVerifyTrailer('docs')}`);
    const moved = (await store.list())[0]!;
    expect(moved.verify).toBe('docs');
    expect(moved.files).toEqual(['docs/requirements.md']);
    expect(moved.outsideFiles).toBe(1);
  });

  it('Git 저장소 루트가 아닌 폴더는 복제하지 않고, 세션 이전 기록으로는 되돌리지 않는다', async () => {
    const { source, workDir } = await createSourceRepository();
    expect(await CheckpointStore.inspectSource(path.join(source, 'api'))).toBeUndefined();
    await expect(CheckpointStore.clone(path.join(source, 'api'), workDir, { branch: BRANCH })).rejects.toThrow(CheckpointError);

    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const firstCommit = await git(source, 'rev-list', '--max-parents=0', 'HEAD');
    await expect(store.restore(firstCommit)).rejects.toThrow('세션 기록에 없는');
  });

  it('commitPaths는 지정한 경로만 커밋하고, 범위 밖 변경은 그대로 남기고, 범위 안에 변경이 없으면 건너뛴다(ADR-096)', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    // 범위 안에 변경이 없으면 undefined(건너뛴다)
    expect(await store.commitPaths(['docs/requirements.md'], '문서: 요구사항')).toBeUndefined();

    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/requirements.md'), '# 요구사항\n');
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String memo; }\n');

    const checkpoint = (await store.commitPaths(['docs/requirements.md'], '문서: 요구사항을 정리한다', undefined, {
      trailers: [formatVerifyTrailer('docs')],
    }))!;

    expect(checkpoint.files).toEqual(['docs/requirements.md']);
    expect(checkpoint.verify).toBe('docs');
    expect(checkpoint.passedStages).toBeUndefined();
    // 범위 밖(api/src/Order.java)의 변경은 커밋되지 않고 그대로 남는다
    expect(await store.pendingFiles()).toEqual(['api/src/Order.java']);
  });

  it.each([
    ['*', 'glob 문자'],
    [':(glob)**', 'pathspec 매직(glob)'],
    ['api/src/*.java', '폴더 안 glob'],
    [':!x.md', 'pathspec 매직(제외)'],
  ])('commitPaths는 경로를 글자 그대로 읽는다: 이름이 %s(%s)인 파일만 커밋하고 다른 바뀐 파일을 끌어들이지 않는다(ADR-218)', async (name) => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await mkdir(path.dirname(path.join(workDir, name)), { recursive: true });
    await writeFile(path.join(workDir, name), 'pathspec\n');
    // 범위 밖의 바뀐 파일(남긴 에이전트 변경을 흉내 낸다)
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String agent; }\n');
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/x.md'), '# x\n');

    const checkpoint = await store.commitPaths([name], '직접 수정: 파일 1개');
    expect(checkpoint?.files).toEqual([name]);
    expect((await store.pendingFiles()).sort()).toEqual(['api/src/Order.java', 'docs/x.md']);
  });

  it('fileAt은 커밋된 파일 내용을 읽고, 작업 트리에서 바뀐 값이나 없는 파일에는 속지 않는다(ADR-157)', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    expect(await store.fileAt('docs/requirements.md')).toBeUndefined();

    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/requirements.md'), '# 요구사항\n');
    await store.commitPaths(['docs/requirements.md'], '문서: 요구사항');

    // 작업 트리를 고쳐도 커밋된 값을 돌려준다
    await writeFile(path.join(workDir, 'docs/requirements.md'), '# 바꾼 값\n');
    expect(await store.fileAt('docs/requirements.md')).toBe('# 요구사항\n');
  });

  it('blobAt은 커밋된 일반·실행 파일의 바이트를 그대로 주고, 없는 경로는 missing이다(이슈 #744)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Run.sh', '#!/bin/sh\necho hi\n');
    await chmod(path.join(root, 'api/src/Run.sh'), 0o755);
    await writeFile(path.join(root, 'api/src/Binary.bin'), Buffer.from([0x00, 0x01, 0xff, 0x41]));
    const checkpoint = (await store.commit('요청: 파일 종류'))!;

    expect(await store.blobAt('api/src/Order.java', checkpoint.sha)).toEqual({ kind: 'file', content: Buffer.from('class Order {}\n'), executable: false });
    // 실행 비트(100755)도 일반 파일과 같이 내용을 준다
    expect(await store.blobAt('api/src/Run.sh', checkpoint.sha)).toEqual({ kind: 'file', content: Buffer.from('#!/bin/sh\necho hi\n'), executable: true });
    // utf8이 아닌 바이트도 그대로 준다(NUL 포함)
    expect(await store.blobAt('api/src/Binary.bin', checkpoint.sha)).toEqual({ kind: 'file', content: Buffer.from([0x00, 0x01, 0xff, 0x41]), executable: false });
    expect(await store.blobAt('api/src/Nope.java', checkpoint.sha)).toEqual({ kind: 'missing' });

    // 작업 트리에서 바뀌어도 커밋된 값을 준다(fileAt과 같은 규칙)
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    expect(await store.blobAt('api/src/Order.java', checkpoint.sha)).toEqual({ kind: 'file', content: Buffer.from('class Order {}\n'), executable: false });
  });

  it('blobAt은 링크(120000)로 커밋된 경로를 unsupported로 알린다(이슈 #744)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const outside = path.join(root, '..', 'outside-secret.txt');
    await writeFile(outside, 'SECRET\n');
    await symlink(outside, path.join(root, 'api/src/link.java'));
    const checkpoint = (await store.commit('요청: 링크'))!;

    expect(await store.blobAt('api/src/link.java', checkpoint.sha)).toEqual({ kind: 'unsupported', mode: '120000' });
    await rm(outside, { force: true });
  });

  it('listBlobs는 커밋된 일반 파일만 꺼내고 링크는 빼며, 작업 트리에서 바꿔도 커밋된 값을 준다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await mkdir(path.join(root, 'tests', 'acceptance', 'nested'), { recursive: true });
    await writeFile(path.join(root, 'tests', 'acceptance', 'a.txt'), 'a\n');
    await writeFile(path.join(root, 'tests', 'acceptance', 'nested', 'run.sh'), '#!/bin/sh\n');
    await chmod(path.join(root, 'tests', 'acceptance', 'nested', 'run.sh'), 0o755);
    const outside = path.join(root, '..', 'outside-list-secret.txt');
    await writeFile(outside, 'SECRET\n');
    await symlink(outside, path.join(root, 'tests', 'acceptance', 'link.txt'));
    const checkpoint = (await store.commit('요청: 평가 자산'))!;

    const blobs = await store.listBlobs(checkpoint.sha, 'tests/acceptance');
    expect(blobs.map((blob) => [blob.path, blob.content.toString('utf8'), blob.executable])).toEqual([
      ['tests/acceptance/a.txt', 'a\n', false],
      ['tests/acceptance/nested/run.sh', '#!/bin/sh\n', true],
    ]);

    await writeFile(path.join(root, 'tests', 'acceptance', 'a.txt'), '바뀜\n');
    expect((await store.listBlobs(checkpoint.sha, 'tests/acceptance')).find((blob) => blob.path.endsWith('a.txt'))?.content.toString('utf8')).toBe('a\n');
    await rm(outside, { force: true });
  });

  it('blobAt은 하위 폴더 프로젝트에서 프로젝트 폴더 기준 경로를 받는다(fileAt과 같다)', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store, projectRoot } = await CheckpointStore.clone(path.join(source, 'api'), workDir, { branch: BRANCH, allowSubfolder: true });
    await mkdir(path.join(projectRoot, 'docs'), { recursive: true });
    await writeFile(path.join(projectRoot, 'docs/requirements.md'), '# 요구사항\n');
    const checkpoint = (await store.commit('문서: 요구사항'))!;

    expect(await store.blobAt('docs/requirements.md', checkpoint.sha)).toEqual({ kind: 'file', content: Buffer.from('# 요구사항\n'), executable: false });
    // 저장소 루트에 있는 파일은 프로젝트 폴더 밖이라 missing이다
    expect(await store.blobAt('README.md', checkpoint.sha)).toEqual({ kind: 'missing' });
  });

  it('commitPaths도 시크릿 값이 든 파일은 커밋하지 않는다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/requirements.issues.json'), '{"token":"sk_live_1234567890"}\n');
    const findSecrets = Object.assign((text: string) => (text.includes('sk_live_1234567890') ? ['TOKEN'] : []), { basisUnchanged: async () => true });

    await expect(store.commitPaths(['docs/requirements.issues.json'], '문서: 이슈 발행 기록', undefined, { findSecrets })).rejects.toThrow(
      'docs/requirements.issues.json (TOKEN)',
    );
    expect(await store.pendingFiles()).toEqual(['docs/requirements.issues.json']);
  });

  it('다른 세션의 작업 복사본과 체크포인트 sha로 레인·통합 세션을 시작할 수 있다(ADR-096): 기준 브랜치는 그 세션이 기록해 둔 값을 물려받는다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const origin = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/requirements.md'), '# 요구사항\n');
    const docsCheckpoint = (await origin.store.commitPaths(['docs/requirements.md'], '문서: 요구사항을 정리한다'))!;
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String memo; }\n');
    await origin.store.commit('요청: 메모 추가');

    // 세션이 origin 브랜치(b-studio/orders-s1)를 체크아웃한 채로도, 문서 체크포인트 시점에서 레인을 새로 시작할 수 있다
    const laneWorkDir = path.join(workDir, '..', 'lane-1');
    const { store: lane, source: info } = await CheckpointStore.clone(workDir, laneWorkDir, { branch: 'b-studio/orders-lane1', ref: docsCheckpoint.sha });

    // 메타의 기준 브랜치는 origin 세션 브랜치가 아니라 origin이 물려받은 실제 기준 브랜치(main)다
    expect(info.base).toBe('main');
    expect(info.originUrl).toBe(remote);
    expect((await lane.repository())?.base).toBe('main');
    expect((await lane.repository())?.branch).toBe('b-studio/orders-lane1');
    // 내용은 문서 체크포인트 시점(메모 추가 전)이다
    expect(await readFile(path.join(laneWorkDir, 'docs/requirements.md'), 'utf8')).toBe('# 요구사항\n');
    expect(await readFile(path.join(laneWorkDir, 'api/src/Order.java'), 'utf8')).toBe('class Order {}\n');
  });

  it('git 오류 메시지에서 주소의 자격 증명을 지운다', () => {
    expect(redactCredentials("fatal: unable to access 'https://bot:ghp_secret@github.com/acme/orders.git/': 403")).toBe(
      "fatal: unable to access 'https://***@github.com/acme/orders.git/': 403",
    );
  });
});

/** 세션이 갈라져 나온 뒤(main) 브랜치에 다른 사람이 커밋을 올린다 */
async function pushToBase(base: string, remote: string, file: string, content: string, message: string): Promise<string> {
  const other = await mkdtemp(path.join(base, 'main-writer-'));
  await execFileAsync('git', ['clone', '-q', '--branch', 'main', remote, other]);
  await mkdir(path.dirname(path.join(other, file)), { recursive: true });
  await writeFile(path.join(other, file), content);
  await git(other, 'add', '-A');
  await git(other, 'commit', '-q', '-m', message);
  await git(other, 'push', '-q', 'origin', 'HEAD');
  return git(other, 'rev-parse', 'HEAD');
}

describe('CheckpointStore main 따라잡기 (ADR-076)', () => {
  it('기준 브랜치가 앞서 있으면 behind로 세고, 다시 가져올 때까지는(throttle) 새 커밋을 보지 못한다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });

    expect(await store.baseStatus(await rememberedFor(store))).toMatchObject({ base: 'main', behind: 0 });

    await pushToBase(base, remote, 'CHANGELOG.md', '# changes\n', 'main 변경');
    // 방금 가져왔으므로(throttle 안) 강제로 다시 가져오지 않으면 새 커밋을 보지 못한다
    const throttled = await store.baseStatus(await rememberedFor(store));
    expect(throttled).toMatchObject({ base: 'main', behind: 0 });

    const forced = await store.baseStatus(await rememberedFor(store), { force: true });
    expect(forced).toMatchObject({ base: 'main', behind: 1 });
    expect(Date.parse(forced.lastFetchedAt)).toBeGreaterThanOrEqual(Date.parse(throttled.lastFetchedAt));
  });

  it('가져올 것이 없으면 병합하지 않고 up-to-date를 돌려준다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const head = await git(workDir, 'rev-parse', 'HEAD');

    expect(await store.integrateBase(await rememberedFor(store))).toMatchObject({ status: 'up-to-date', commits: [], files: [] });
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(head);
  });

  it('main을 병합 커밋으로 따라잡는다: 첫 부모는 이 세션, 두 번째 부모는 main이다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');
    await writeFile(order, 'class Order { String mine; }\n');
    const mine = (await store.commit('요청: 내 변경'))!;

    const theirs = await pushToBase(base, remote, 'CHANGELOG.md', '# changes\n', 'main 변경');

    const result = await store.integrateBase(await rememberedFor(store));
    expect(result).toMatchObject({
      status: 'merged',
      remoteSha: theirs,
      files: ['CHANGELOG.md'],
      previous: mine.sha,
      commits: [{ sha: theirs, subject: 'main 변경', author: 'test' }],
      checkpoint: { message: 'main을 따라잡는다 (1커밋)', files: ['CHANGELOG.md'] },
    });
    expect(await readFile(path.join(workDir, 'CHANGELOG.md'), 'utf8')).toBe('# changes\n');
    // 내 변경은 그대로 남는다
    expect(await readFile(order, 'utf8')).toBe('class Order { String mine; }\n');

    const parents = (await git(workDir, 'rev-list', '--parents', '-n1', result.checkpoint!.sha)).split(' ');
    expect(parents[0]).toBe(result.checkpoint!.sha);
    expect(parents[1]).toBe(mine.sha);
    expect(parents[2]).toBe(theirs);
  });

  it('main과 같은 곳을 고쳤으면 아무것도 바꾸지 않고 충돌한 파일을 알린다', async () => {
    const { base, source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    const order = path.join(workDir, 'api/src/Order.java');
    await writeFile(order, 'class Order { String mine; }\n');
    const mine = (await store.commit('요청: 내 변경'))!;

    await pushToBase(base, remote, 'api/src/Order.java', 'class Order { String main; }\n', 'main 변경');

    const error = await store.integrateBase(await rememberedFor(store)).then(
      () => undefined,
      (reason: unknown) => reason,
    );
    expect(error).toBeInstanceOf(RemoteConflictError);
    expect((error as RemoteConflictError).conflicts).toEqual(['api/src/Order.java']);
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(mine.sha);
    expect(await store.pendingFiles()).toEqual([]);
    expect(await readFile(order, 'utf8')).toBe('class Order { String mine; }\n');
    await expect(git(workDir, 'rev-parse', '--verify', '--quiet', 'MERGE_HEAD')).rejects.toThrow();
  });

  it('체크포인트로 남기지 않은 변경이 있으면 따라잡지 않는다', async () => {
    const { source, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String pending; }\n');

    await expect(store.integrateBase(await rememberedFor(store))).rejects.toThrow('체크포인트로 저장하지 않은 변경');
  });
});

/** 폴더 열기(ADR-067)가 하듯, root의 .git/info/exclude에 패턴을 더해 그 경로를 이 저장소의 git 추적에서 뺀다 */
async function excludeFromRoot(pattern: string): Promise<void> {
  await mkdir(path.join(root, '.git', 'info'), { recursive: true });
  await appendFile(path.join(root, '.git', 'info', 'exclude'), `${pattern}\n`);
}

describe('CheckpointStore 생성 파일(제외됨) 스냅샷 (ADR-141, 도그푸딩 마찰 127)', () => {
  it('실패한 실행이 고친 생성 파일(git 추적 밖)도 discard가 되돌리고, 새로 생긴 파일은 지운다', async () => {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml', 'Dockerfile.b-studio'] });
    const start = await store.init();
    // 폴더 열기가 쓴 생성 파일을 세션 시작 뒤에 끼워 넣는 것과 같은 순서(overlayGeneratedFiles 다음에 스냅샷)
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await excludeFromRoot('Dockerfile.b-studio');
    await store.refreshExcludedSnapshot(start.sha);

    // 실패할 실행: 추적되는 파일, 기존 생성 파일, 새로 찾은 서비스의 Dockerfile을 모두 고친다
    await write('api/src/Order.java', 'class Order { int broken }\n');
    await write('studio.yaml', 'version: 2\nworkflow:\n  tests: true\n');
    await write('Dockerfile.b-studio', 'FROM node\n');

    const { files } = await store.discard();

    expect(files.sort()).toEqual(['Dockerfile.b-studio', 'api/src/Order.java', 'studio.yaml']);
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    expect(await read('studio.yaml')).toBe('version: 1\n');
    await expect(read('Dockerfile.b-studio')).rejects.toThrow();
  });

  it('대상 체크포인트에 생성 파일 스냅샷이 없으면(기능 이전 체크포인트) 생성 파일을 지우지 않는다(도그푸딩 회귀: 세션 재개가 studio.yaml·compose를 지웠다)', async () => {
    // 스냅샷 기능 이전에 만든 체크포인트를 흉내 낸다: excludedFiles 없이 시작한다
    const before = new CheckpointStore(root);
    await before.init();
    await write('studio.yaml', 'version: 1\n');
    await write('compose.b-studio.yaml', 'services: {}\n');
    await excludeFromRoot('/studio.yaml');
    await excludeFromRoot('/compose.b-studio.yaml');
    await write('api/src/Order.java', 'class Order { int pending }\n');

    // 기능이 들어온 뒤 같은 저장소를 다시 연다. HEAD 체크포인트에는 스냅샷이 없다
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml', 'compose.b-studio.yaml'] });
    const { files } = await store.discard();

    expect(files).toEqual(['api/src/Order.java']);
    expect(await read('studio.yaml')).toBe('version: 1\n');
    expect(await read('compose.b-studio.yaml')).toBe('services: {}\n');
  });

  it('버리기 전에 생성 파일도 백업한다', async () => {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    const start = await store.init();
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await store.refreshExcludedSnapshot(start.sha);

    await write('studio.yaml', 'version: 2\n');
    const { backup } = await store.discard();
    expect(backup).toMatchObject({ files: ['studio.yaml'] });
    expect(await read('studio.yaml')).toBe('version: 1\n');
    // 버리기 전 생성 파일 내용이 백업에 남는다
    expect(await readFile(path.join(root, '.git/b-studio/discarded', backup!.id, 'excluded/studio.yaml'), 'utf8')).toBe('version: 2\n');
  });

  it('더 이른 체크포인트로 복원하면 생성 파일도 그 시점 내용으로 돌아간다', async () => {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    const start = await store.init();
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await store.refreshExcludedSnapshot(start.sha);

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const checkpoint1 = (await store.commit('요청: 메모'))!;

    await write('studio.yaml', 'version: 2\n');
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    await store.commit('요청: 필드 추가');

    // 체크포인트 사이에 아직 체크포인트로 남기지 않은(중간에 바뀐) 내용도 있는 채로 복원한다
    await write('studio.yaml', 'version: 3-mid-flight\n');
    const { files } = await store.restore(checkpoint1.sha);

    expect(files).toContain('studio.yaml');
    expect(await read('studio.yaml')).toBe('version: 1\n');
  });

  it('commitPaths로 문서만 남긴 체크포인트는 생성 파일 변경을 받아들이지 않아, 뒤이은 discard가 그대로 되돌린다', async () => {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    const start = await store.init();
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await store.refreshExcludedSnapshot(start.sha);

    // 실패할 실행: 문서와 studio.yaml을 함께 고친다
    await mkdir(path.join(root, 'docs'), { recursive: true });
    await write('docs/requirements.md', '# 요구사항\n');
    await write('studio.yaml', 'version: 2\n');

    // 지키기: 되돌리기 전에 문서만 먼저 체크포인트로 남긴다(protectPendingDocsBeforeDiscard와 같은 모양)
    const docsCheckpoint = await store.commitPaths(['docs/requirements.md'], '지키기: 문서를 남긴다');
    expect(docsCheckpoint).toBeDefined();

    // 남은 변경(studio.yaml)을 버린다 — commitPaths가 생성 파일의 "지금 디스크" 상태를 받아들였다면 여기서 못 돌아간다
    const { files } = await store.discard();
    expect(files).toEqual(['studio.yaml']);
    expect(await read('studio.yaml')).toBe('version: 1\n');
    expect(await read('docs/requirements.md')).toBe('# 요구사항\n');
  });

  it('git이 무시하지 않는(평범하게 추적되는) studio.yaml은 생성 파일 스냅샷이 건드리지 않는다', async () => {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    await write('studio.yaml', 'version: 1\n');
    await store.init(); // 제외하지 않았으므로 studio.yaml은 평범하게 커밋된다

    expect(await store.pendingExcludedFiles()).toEqual([]);

    await write('studio.yaml', 'version: 2\n');
    await write('api/src/Order.java', 'class Order { int broken }\n');
    const { files } = await store.discard();

    // 평범하게 추적되는 파일은 git 쪽(pendingFiles) 경로로 되돌아간다 — 생성 파일 쪽 로직이 중복으로 손대지 않는다
    expect(files.sort()).toEqual(['api/src/Order.java', 'studio.yaml']);
    expect(await read('studio.yaml')).toBe('version: 1\n');
  });

  it('excludedFiles를 주지 않으면(평범한 세션) 아무 영향이 없다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    expect(await store.pendingExcludedFiles()).toEqual([]);
    await expect(store.refreshExcludedSnapshot()).resolves.toBeUndefined();
  });

  it('내 폴더 세션(workspace: local)처럼 작업 폴더 밖 별도 gitDir을 쓰면, 원본 폴더의 exclude와 무관하게 studio.yaml을 평범하게 추적한다', async () => {
    // registerFolder가 원본 폴더(root)의 .git/info/exclude에 studio.yaml을 뺀 상태를 흉내 낸다
    await git(root, 'init', '-q', '-b', 'main');
    await git(root, 'add', '-A');
    await git(root, 'commit', '-q', '-m', '내 커밋');
    await excludeFromRoot('/studio.yaml');
    await write('studio.yaml', 'version: 1\n');

    // CheckpointStore는 별도 gitDir(세션 상태 폴더)을 쓴다 — 원본 폴더의 .git/info/exclude를 보지 않는다
    const gitDir = path.join(root, '..', `${path.basename(root)}-state`, '.git');
    const store = new CheckpointStore(root, { gitDir, excludedFiles: async () => ['studio.yaml'] });
    await store.init('세션 시작 (내 폴더)');

    // excludedFiles를 줬어도, 이 저장소(별도 gitDir) 기준으로는 studio.yaml이 무시 대상이 아니므로 평범하게 추적된다
    expect(await store.pendingExcludedFiles()).toEqual([]);
    expect(await store.pendingFiles()).toEqual([]); // 이미 세션 시작 커밋에 들어갔다

    await write('studio.yaml', 'version: 2\n');
    expect(await store.pendingFiles()).toEqual(['studio.yaml']);
    const { files } = await store.discard();
    expect(files).toEqual(['studio.yaml']);
    expect(await read('studio.yaml')).toBe('version: 1\n');

    // 원본 폴더의 .git은 그대로다(별도 gitDir이라 건드리지 않는다)
    expect(await git(root, 'log', '--format=%s')).toBe('내 커밋');
  });
});

describe('CheckpointStore 검증한 내용만 커밋한다 (이슈 #677)', () => {
  const staged = async () => (await execFileAsync('git', ['-C', root, 'diff', '--cached', '--name-only'])).stdout.trim();

  it('스테이징된 내용이 검증한 지문과 같으면 커밋한다. 지문은 git이 스테이징할 때의 blob id다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('api/src/New.java', 'class New {}\n');
    const prints = await store.stagedFingerprints(await store.pendingFiles());
    expect([...prints.keys()].sort()).toEqual(['api/src/New.java', 'api/src/Order.java']);
    const expected = (await execFileAsync('git', ['-C', root, 'hash-object', 'api/src/Order.java'])).stdout.trim();
    expect(prints.get('api/src/Order.java')).toBe(`blob:${expected}`);

    const checkpoint = await store.commit('feat: 메모', undefined, { expectStaged: prints });
    expect(checkpoint?.files.sort()).toEqual(['api/src/New.java', 'api/src/Order.java']);
  });

  it('지문을 뜬 뒤에 내용이 바뀌었으면 커밋하지 않고 스테이징을 푼다. 작업 복사본은 그대로 둔다', async () => {
    const store = new CheckpointStore(root);
    const first = await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const prints = await store.stagedFingerprints(await store.pendingFiles());
    // 검증이 끝난 뒤, 커밋 전에 다른 내용으로 바뀌었다
    await write('api/src/Order.java', 'class Order { String memo; /* 검증하지 않은 줄 */ }\n');

    const failure = await store.commit('feat: 메모', undefined, { expectStaged: prints }).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(StagedMismatchError);
    expect((failure as StagedMismatchError).files).toEqual(['api/src/Order.java']);
    expect((failure as Error).message).toContain('검증한 뒤에 바뀐 파일');
    expect((await store.list(5))[0]!.sha).toBe(first.sha);
    expect(await staged()).toBe('');
    expect(await read('api/src/Order.java')).toContain('검증하지 않은 줄');
    // 다시 지문을 뜨면(다시 검증하면) 커밋된다
    expect(await store.commit('feat: 메모', undefined, { expectStaged: await store.stagedFingerprints(await store.pendingFiles()) })).toBeDefined();
  });

  it('검증에 없던 파일이 스테이징되거나, 검증한 변경이 사라졌으면 커밋하지 않는다', async () => {
    const store = new CheckpointStore(root);
    const first = await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const prints = await store.stagedFingerprints(await store.pendingFiles());

    // 검증한 뒤에 새 파일이 생겼다
    await write('api/src/Sneaked.java', 'class Sneaked {}\n');
    const added = await store.commit('feat: 메모', undefined, { expectStaged: prints }).catch((error: unknown) => error);
    expect((added as StagedMismatchError).files).toEqual(['api/src/Sneaked.java']);
    await rm(path.join(root, 'api/src/Sneaked.java'));

    // 검증한 변경이 원래대로 돌아갔다(검증한 조합이 아니다)
    await write('api/src/Extra.java', 'class Extra {}\n');
    const both = await store.stagedFingerprints(await store.pendingFiles());
    await write('api/src/Order.java', 'class Order {}\n');
    const reverted = await store.commit('feat: 메모', undefined, { expectStaged: both }).catch((error: unknown) => error);
    expect((reverted as StagedMismatchError).files).toEqual(['api/src/Order.java']);
    expect((await store.list(5))[0]!.sha).toBe(first.sha);
    expect(await staged()).toBe('');
  });

  it('지운 파일은 "없음"으로, 링크는 링크로 지문을 뜬다. 지운 것이 되살아났으면 다르다고 본다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await rm(path.join(root, 'api/src/Order.java'));
    await execFileAsync('ln', ['-s', '/etc/hosts', path.join(root, 'api/src/hosts')]);
    const prints = await store.stagedFingerprints(['api/src/Order.java', 'api/src/hosts', 'api/src']);
    expect(Object.fromEntries(prints)).toEqual({ 'api/src/Order.java': 'missing', 'api/src/hosts': 'link:/etc/hosts', 'api/src': 'other' });
    await rm(path.join(root, 'api/src/hosts'));

    const deletion = new Map([['api/src/Order.java', 'missing']]);
    await write('api/src/Order.java', 'class Order { /* 되살아남 */ }\n');
    await expect(store.commit('chore: 지움', undefined, { expectStaged: deletion })).rejects.toBeInstanceOf(StagedMismatchError);
    await rm(path.join(root, 'api/src/Order.java'));
    expect((await store.commit('chore: 지움', undefined, { expectStaged: deletion }))?.files).toEqual(['api/src/Order.java']);
  });

  it('줄 끝 변환이 켜진 저장소에서도 같은 내용이면 같다고 본다(지문과 인덱스가 같은 변환을 거친다)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await execFileAsync('git', ['-C', root, 'config', 'core.autocrlf', 'input']);
    await write('api/src/Order.java', 'class Order {\r\n  String memo;\r\n}\r\n');
    const prints = await store.stagedFingerprints(await store.pendingFiles());
    expect(await store.commit('feat: 메모', undefined, { expectStaged: prints })).toBeDefined();
  });
});

describe('CheckpointStore 생성 파일도 검증한 내용만 기준선으로 남긴다 (#775)', () => {
  /** studio.yaml을 추적 밖 생성 파일로 두고 version: 1을 기준선으로 남긴 저장소 */
  async function storeWithSpec(): Promise<{ store: CheckpointStore; start: string }> {
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    const start = await store.init();
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await store.refreshExcludedSnapshot(start.sha);
    return { store, start: start.sha };
  }

  it('검증한 뒤에 생성 파일이 바뀌었으면 체크포인트를 남기지 않고, 기준선도 바꾸지 않는다', async () => {
    const { store, start } = await storeWithSpec();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('studio.yaml', 'version: 2\n');
    const tracked = await store.stagedFingerprints(await store.pendingFiles());
    const excluded = await store.stagedFingerprints(await store.pendingExcludedFiles());
    // 게이트가 끝난 뒤, 커밋 전에 생성 파일이 검증하지 않은 내용으로 바뀌었다
    await write('studio.yaml', 'version: 3-unverified\n');

    const failure = await store.commit('feat: 메모', undefined, { expectStaged: tracked, expectExcluded: excluded }).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(StagedMismatchError);
    expect((failure as StagedMismatchError).files).toEqual(['studio.yaml']);
    expect((await store.list(5))[0]!.sha).toBe(start);
    // 기준선은 그대로라 되돌리면 검증 전 내용으로 돌아간다
    await store.discard();
    expect(await read('studio.yaml')).toBe('version: 1\n');
  });

  it('검증에 없던 생성 파일 변경도 다르다고 본다', async () => {
    const { store } = await storeWithSpec();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const tracked = await store.stagedFingerprints(await store.pendingFiles());
    await write('studio.yaml', 'version: 2-sneaked\n');

    const failure = await store.commit('feat: 메모', undefined, { expectStaged: tracked, expectExcluded: new Map() }).catch((error: unknown) => error);
    expect((failure as StagedMismatchError).files).toEqual(['studio.yaml']);
  });

  it('검증한 내용 그대로면 체크포인트를 남기고 그 내용을 기준선으로 쓴다', async () => {
    const { store } = await storeWithSpec();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await write('studio.yaml', 'version: 2\n');
    const tracked = await store.stagedFingerprints(await store.pendingFiles());
    const excluded = await store.stagedFingerprints(await store.pendingExcludedFiles());

    expect(await store.commit('feat: 메모', undefined, { expectStaged: tracked, expectExcluded: excluded })).toBeDefined();
    await write('studio.yaml', 'version: 3\n');
    await store.discard();
    expect(await read('studio.yaml')).toBe('version: 2\n');
  });

  it('생성 파일만 바뀐 실행의 기준선 갱신도 검증한 지문과 견준다', async () => {
    const { store, start } = await storeWithSpec();
    await write('studio.yaml', 'version: 2\n');
    const excluded = await store.stagedFingerprints(await store.pendingExcludedFiles());
    await write('studio.yaml', 'version: 3-unverified\n');

    await expect(store.refreshExcludedSnapshot(start, excluded)).rejects.toBeInstanceOf(StagedMismatchError);
    await store.discard();
    expect(await read('studio.yaml')).toBe('version: 1\n');

    await write('studio.yaml', 'version: 2\n');
    await store.refreshExcludedSnapshot(start, excluded);
    expect(await store.pendingExcludedFiles()).toEqual([]);
  });
});

describe('인덱스 잠금 충돌(#682)', () => {
  const lockPath = () => path.join(root, '.git/index.lock');

  it('다른 git이 인덱스 잠금을 쥐고 있어도 잠금이 풀리면 체크포인트를 남긴다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    // 다른 git 프로세스가 인덱스를 쓰는 중인 상태: 잠금 파일이 있다가 잠시 뒤 사라진다
    await writeFile(lockPath(), '');
    const release = setTimeout(() => void rm(lockPath(), { force: true }), 250);

    const checkpoint = await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run'])] });
    clearTimeout(release);

    expect(checkpoint?.files).toEqual(['api/src/Order.java']);
    expect(await store.pendingFiles()).toEqual([]);
  });

  it('잠금이 끝내 풀리지 않으면 잠금 파일을 지우지 않고 원래의 오류로 끝낸다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    await writeFile(lockPath(), '');

    const started = Date.now();
    await expect(store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run'])] })).rejects.toThrow(/index\.lock/);
    // 바로 포기하지 않고 기다려 봤다
    expect(Date.now() - started).toBeGreaterThan(2_000);
    // 살아 있는 git의 잠금일 수 있으므로 건드리지 않는다
    expect(await readFile(lockPath(), 'utf8')).toBe('');
    // 변경은 작업 복사본에 그대로 있다
    await rm(lockPath());
    expect(await store.pendingFiles()).toEqual(['api/src/Order.java']);
  });

  it('git을 부를 때 선택적 잠금을 끈다 — 상태를 읽는 명령이 인덱스 잠금을 잡지 않는다', async () => {
    // 진짜 git 앞에 환경 변수를 받아 적는 껍데기를 둔다
    const seen = path.join(root, '..', `${path.basename(root)}.optional-locks`);
    const wrapper = path.join(root, '..', `${path.basename(root)}.git-wrapper.sh`);
    await writeFile(wrapper, `#!/bin/sh\nprintf '%s\\n' "\${GIT_OPTIONAL_LOCKS-unset}" >> '${seen}'\nexec git "$@"\n`);
    await chmod(wrapper, 0o755);
    const store = new CheckpointStore(root, { gitBin: wrapper });
    await store.init();
    await store.pendingFiles();

    const values = (await readFile(seen, 'utf8')).trim().split('\n');
    expect(values.length).toBeGreaterThan(0);
    expect(new Set(values)).toEqual(new Set(['0']));
  });

  it('잠금 충돌만 다시 해 볼 실패로 본다', () => {
    expect(isIndexLockFailure("fatal: Unable to create '/w/.git/index.lock': File exists.\n\nAnother git process seems to be running in this repository")).toBe(true);
    expect(isIndexLockFailure("error: could not lock config file .git/config: File exists")).toBe(false);
    expect(isIndexLockFailure("fatal: pathspec 'index.lock' did not match any files")).toBe(false);
    expect(isIndexLockFailure('')).toBe(false);
  });

  it('pendingFingerprint: 바뀐 파일의 경로와 내용으로 지문을 만들고, 내용이 바뀌거나 지워지면 달라진다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    // 갓 만든 세션은 바뀐 파일이 없어 빈 지문이다
    expect(await store.pendingFingerprint()).toBe('');

    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const edited = await store.pendingFingerprint();
    expect(edited).toContain('api/src/Order.java');
    // 같은 내용을 다시 재면 지문이 같다
    expect(await store.pendingFingerprint()).toBe(edited);

    // 내용이 바뀌면 지문이 달라진다
    await write('api/src/Order.java', 'class Order { String memo; String note; }\n');
    expect(await store.pendingFingerprint()).not.toBe(edited);

    // 새 파일도 지문에 들어간다
    await write('api/src/Extra.java', 'class Extra {}\n');
    expect(await store.pendingFingerprint()).toContain('api/src/Extra.java');

    // 추적하던 파일이 지워지면 없어진 표시가 들어간다(빈 파일과 가른다)
    await rm(path.join(root, 'api/src/Order.java'));
    expect(await store.pendingFingerprint()).toContain('api/src/Order.java deleted');
  });
});

describe('jangseung이 부르는 git은 저장소 훅을 쓰지 않는다 (이슈 #699)', () => {
  const marker = () => path.join(root, 'hook-ran');
  const hook = () => `#!/bin/sh\n: > '${marker()}'\nexit 1\n`;

  it('저장소의 pre-commit 훅이 있어도(jangseung 설정을 지워 기본 훅 폴더를 쓰게 해도) 체크포인트를 남기되 훅은 돌지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    // b-studio가 설정한 core.hooksPath를 지워 기본 훅 폴더(.git/hooks)를 쓰게 하고, 실패하는 훅을 심는다
    await execFileAsync('git', ['-C', root, 'config', '--unset', 'core.hooksPath']);
    await writeFile(path.join(root, '.git/hooks/pre-commit'), hook());
    await chmod(path.join(root, '.git/hooks/pre-commit'), 0o755);
    await write('api/src/Order.java', 'class Order { String memo; }\n');

    const checkpoint = await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run'])] });
    expect(checkpoint?.files).toEqual(['api/src/Order.java']);
    // 훅이 돌지 않았다(돌면 표시 파일이 생기고 커밋이 실패한다)
    await expect(stat(marker())).rejects.toThrow();
  });

  it('core.hooksPath를 다른 폴더로 바꿔도(에이전트가 husky를 넣은 경우) 그 훅은 돌지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const hooks = path.join(root, '..', `${path.basename(root)}.husky`);
    await mkdir(hooks, { recursive: true });
    await writeFile(path.join(hooks, 'pre-commit'), hook());
    await chmod(path.join(hooks, 'pre-commit'), 0o755);
    await execFileAsync('git', ['-C', root, 'config', 'core.hooksPath', hooks]);
    await write('api/src/Order.java', 'class Order { String memo; }\n');

    const checkpoint = await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run'])] });
    expect(checkpoint?.files).toEqual(['api/src/Order.java']);
    await expect(stat(marker())).rejects.toThrow();
  });
});

describe('jangseung이 부르는 git은 replace refs를 믿지 않는다 (이슈 #1786)', () => {
  it('에이전트가 replace ref로 커밋의 부모를 바꿔치기해도 조상 판정은 실제 그래프를 본다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String a; }\n');
    const a = (await store.commit('요청: A'))!.sha;
    await write('api/src/Order.java', 'class Order { String b; }\n');
    const c = (await store.commit('요청: B'))!.sha;
    const tree = (await git(root, 'rev-parse', `${c}^{tree}`)).trim();
    const orphan = (await git(root, 'commit-tree', tree, '-m', 'orphan')).trim();
    await git(root, 'replace', '--graft', c, orphan);
    // 하드닝 없는 git은 속는다(시험이 헛돌지 않는지 먼저 본다)
    await expect(git(root, 'merge-base', '--is-ancestor', a, c)).rejects.toThrow();
    expect(await store.isAncestorOf(a, c)).toBe(true);
  });
});

describe('jangseung이 부르는 git은 info/grafts를 믿지 않는다 (이슈 #1786)', () => {
  it('에이전트가 .git/info/grafts로 커밋의 부모를 바꿔치기해도 조상 판정은 실제 그래프를 본다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String a; }\n');
    const a = (await store.commit('요청: A'))!.sha;
    await write('api/src/Order.java', 'class Order { String b; }\n');
    const c = (await store.commit('요청: B'))!.sha;
    const tree = (await git(root, 'rev-parse', `${c}^{tree}`)).trim();
    const orphan = (await git(root, 'commit-tree', tree, '-m', 'orphan')).trim();
    await mkdir(path.join(root, '.git/info'), { recursive: true });
    await writeFile(path.join(root, '.git/info/grafts'), `${c} ${orphan}\n`);
    await expect(git(root, 'merge-base', '--is-ancestor', a, c)).rejects.toThrow();
    expect(await store.isAncestorOf(a, c)).toBe(true);
  });
});

describe('올리기 전에 작업 복사본의 Git을 믿지 않는다 (이슈 #699)', () => {
  /** 원격(bare)의 세션 브랜치 끝 sha. 없으면 undefined */
  const remoteBranch = (remote: string) => git(remote, 'rev-parse', '--verify', '--quiet', `refs/heads/${BRANCH}`).catch(() => undefined);
  const commitA = async (workDir: string, store: CheckpointStore) => {
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String a; }\n');
    await store.commit('요청: A');
  };

  it('b-studio.branch 설정을 main으로 바꿔도 올리기는 기억한 세션 브랜치로만 간다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, store);
    const remembered = await rememberedFor(store);
    // 에이전트가 세션 브랜치 설정(config)을 main으로 바꾼다 — 그래도 올리기는 기억한 브랜치로 가야 한다
    await git(workDir, 'config', 'b-studio.branch', 'main');

    await store.push(remembered);
    // 세션 브랜치로만 올라갔고, 원격의 main은 그대로다
    expect(await remoteBranch(remote)).toBe((await store.headState()).head);
    expect(await git(remote, 'rev-parse', 'refs/heads/main')).toBe(await git(source, 'rev-parse', 'main'));
  });

  it('remote.origin.url이 기억한 주소와 다르면 멈추고 아무것도 올리지 않는다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, store);
    const remembered = await rememberedFor(store);
    await git(workDir, 'remote', 'set-url', 'origin', path.join(root, 'evil.git'));

    await expect(store.push(remembered)).rejects.toThrow(/remote\.origin\.url/);
    expect(await remoteBranch(remote)).toBeUndefined();
  });

  it('url.*.insteadOf 같은 설정이 있으면 멈추고 아무것도 올리지 않는다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, store);
    const remembered = await rememberedFor(store);
    await git(workDir, 'config', 'url.file:///evil/.insteadOf', 'https://evil/');

    await expect(store.push(remembered)).rejects.toThrow(/저장소 설정/);
    expect(await remoteBranch(remote)).toBeUndefined();
  });

  it('HEAD가 기억한 체크포인트와 다르면(에이전트가 직접 커밋) 멈추고 아무것도 올리지 않는다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, store);
    const remembered = await rememberedFor(store);
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String b; }\n');
    await git(workDir, 'add', '-A');
    await git(workDir, 'commit', '-q', '-m', '에이전트가 직접 커밋');

    await expect(store.push(remembered)).rejects.toThrow(/체크포인트/);
    expect(await remoteBranch(remote)).toBeUndefined();
  });

  it('원격 가져오기도 기억한 Git과 다르면 멈춘다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, store);
    const remembered = await rememberedFor(store);
    await git(workDir, 'checkout', '-q', '--detach');

    await expect(store.integrateRemote(remembered)).rejects.toThrow(/브랜치/);
  });

  it('저장소 설정을 읽지 못하면 빈 목록으로 넘기지 않고 올리기를 멈춘다', async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store: base } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await commitA(workDir, base);
    // 저장소 설정 목록(`git config --list`)만 실패하는 껍데기를 둔다(설정을 읽지 못하는 경우)
    const wrapper = path.join(root, '..', `${path.basename(root)}.config-fail.sh`);
    await writeFile(wrapper, `#!/bin/sh\ncase "$*" in *"config --list"*) exit 1;; esac\nexec git "$@"\n`);
    await chmod(wrapper, 0o755);
    const store = new CheckpointStore(workDir, { gitBin: wrapper });
    const remembered = await rememberedFor(store);

    await expect(store.push(remembered)).rejects.toThrow();
    expect(await remoteBranch(remote)).toBeUndefined();
  });

  it('원격 주소를 바꾸면 baseStatus가 원격(fetch)에 닿기 전에 멈춘다', async () => {
    const { source, workDir } = await createSourceRepository();
    await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    // baseStatus가 부르는 git을 가로채 원격 명령(fetch·ls-remote)이 불렸는지 본다
    const log = path.join(root, '..', `${path.basename(root)}.git-calls`);
    const wrapper = path.join(root, '..', `${path.basename(root)}.git-spy.sh`);
    await writeFile(wrapper, `#!/bin/sh\nprintf '%s\\n' "$*" >> '${log}'\nexec git "$@"\n`);
    await chmod(wrapper, 0o755);
    const store = new CheckpointStore(workDir, { gitBin: wrapper });
    const remembered = await rememberedFor(store);
    await git(workDir, 'remote', 'set-url', 'origin', path.join(root, 'evil.git'));

    await expect(store.baseStatus(remembered, { force: true })).rejects.toThrow(/remote\.origin\.url/);
    // 원격에 닿는 명령(fetch·ls-remote)이 한 번도 불리지 않았다
    const calls = await readFile(log, 'utf8').catch(() => '');
    expect(calls).not.toMatch(/fetch|ls-remote/);
  });
});


describe('체크포인트는 기대한 부모 위에만 만든다 (이슈 #706)', () => {
  /** b-studio가 만든 것처럼 보이게 꾸민 커밋(작성자 이메일과 통과 트레일러를 흉내 낸다). 무시되는 파일만 강제로 더한다 */
  async function forgeCommit(): Promise<string> {
    await mkdir(path.join(root, 'node_modules'), { recursive: true });
    await writeFile(path.join(root, 'node_modules/forged.js'), 'forged\n');
    await execFileAsync('git', ['-C', root, 'add', '-f', 'node_modules/forged.js']);
    await execFileAsync('git', ['-C', root, '-c', 'user.name=b-studio', '-c', 'user.email=checkpoints@b-studio.local', 'commit', '-q', '-m', '꾸민 커밋', '-m', formatWorkflowTrailer(['run', 'contract_check', 'test', 'review'])]);
    return git(root, 'rev-parse', 'HEAD');
  }

  it('기억한 HEAD를 주면, 그 사이에 끼워 넣은 커밋 위에는 체크포인트를 만들지 않는다', async () => {
    const store = new CheckpointStore(root);
    const start = await store.init();
    const forged = await forgeCommit();
    await write('api/src/Order.java', 'class Order { String memo; }\n');

    await expect(store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run'])], expectedHead: start.sha })).rejects.toThrow(/HEAD/);
    // 끼워 넣은 커밋 위에 아무것도 쌓이지 않았고 스테이징도 남지 않았다
    expect(await git(root, 'rev-parse', 'HEAD')).toBe(forged);
    expect(await git(root, 'diff', '--cached', '--name-only')).toBe('');
  });

  it('스테이징한 뒤 커밋하기 전에 다른 프로세스가 커밋을 끼워 넣으면 그 위에 쌓지 않는다(원자적으로 비교해 바꾼다)', async () => {
    const base = new CheckpointStore(root);
    await base.init();
    const before = await git(root, 'rev-parse', 'HEAD');
    // `git add -A`가 끝난 직후에 한 번, 다른 인덱스로 빈 커밋을 하나 끼워 넣는 껍데기
    const marker = path.join(root, '..', `${path.basename(root)}.inserted`);
    const wrapper = path.join(root, '..', `${path.basename(root)}.git-insert.sh`);
    const index = path.join(root, '..', `${path.basename(root)}.other-index`);
    await writeFile(
      wrapper,
      `#!/bin/sh
git "$@" || exit $?
case "$*" in *" add -A"*)
  if [ ! -e '${marker}' ]; then
    : > '${marker}'
    GIT_INDEX_FILE='${index}' git -C '${root}' read-tree HEAD
    GIT_INDEX_FILE='${index}' git -C '${root}' -c user.name=b-studio -c user.email=checkpoints@b-studio.local commit -q --allow-empty -m '끼워 넣은 커밋' -m '${formatWorkflowTrailer(['run'])}'
  fi;;
esac
`,
    );
    await chmod(wrapper, 0o755);
    const store = new CheckpointStore(root, { gitBin: wrapper });
    await write('api/src/Order.java', 'class Order { String memo; }\n');

    const outcome = await store.commit('요청: 메모 추가', '검증 결과').then(
      (checkpoint) => checkpoint,
      (error: unknown) => error,
    );
    const inserted = await git(root, 'rev-parse', 'HEAD~0');
    expect(inserted).not.toBe(before);
    // 끼워 넣은 커밋은 그대로 HEAD에 있고, 그 위에 b-studio의 체크포인트가 쌓이지 않았다
    expect(await git(root, 'log', '-1', '--format=%s')).toBe('끼워 넣은 커밋');
    expect(outcome).toBeInstanceOf(CheckpointError);
  });

  it('기억한 HEAD와 같으면 평소처럼 남기고, 커밋 모양(메시지 문단·트레일러·작성자)은 git commit과 같다', async () => {
    const store = new CheckpointStore(root);
    const start = await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const checkpoint = await store.commit('요청: 메모 추가', '## 검증 결과  \n\n\n- run 통과\n', { trailers: [formatWorkflowTrailer(['run', 'review'])], expectedHead: start.sha });
    expect(checkpoint?.passedStages).toEqual(['run', 'review']);
    expect(await git(root, 'rev-parse', 'HEAD^')).toBe(start.sha);
    expect(await git(root, 'log', '-1', '--format=%B')).toBe('요청: 메모 추가\n\n## 검증 결과\n\n- run 통과\n\nWorkflow-Passed: run, review');
    expect(await git(root, 'log', '-1', '--format=%ae %ce')).toBe('checkpoints@b-studio.local checkpoints@b-studio.local');
    expect(await git(root, 'status', '--porcelain')).toBe('');
  });

  it('문서만 남기는 커밋(commitPaths)도 기억한 HEAD와 다르면 남기지 않는다', async () => {
    const store = new CheckpointStore(root);
    const start = await store.init();
    const forged = await forgeCommit();
    await write('README.md', '# 문서\n');

    await expect(store.commitPaths(['README.md'], 'docs: 문서', undefined, { expectedHead: start.sha })).rejects.toThrow(/HEAD/);
    expect(await git(root, 'rev-parse', 'HEAD')).toBe(forged);
  });
});

describe('작업 복사본의 git 설정을 펼쳐 읽고 더 넓게 막는다 (이슈 #706)', () => {
  const remoteBranch = (remote: string) => git(remote, 'rev-parse', '--verify', '--quiet', `refs/heads/${BRANCH}`).catch(() => undefined);
  const prepare = async () => {
    const { source, remote, workDir } = await createSourceRepository();
    const { store } = await CheckpointStore.clone(source, workDir, { branch: BRANCH });
    await writeFile(path.join(workDir, 'api/src/Order.java'), 'class Order { String a; }\n');
    await store.commit('요청: A');
    const evil = path.join(root, 'evil.git');
    await execFileAsync('git', ['init', '-q', '--bare', evil]);
    return { store, remote, workDir, evil, remembered: await rememberedFor(store) };
  };

  it('include.path로 끌어온 pushInsteadOf가 있으면 멈추고 아무 데도 올리지 않는다', async () => {
    const { store, remote, workDir, evil, remembered } = await prepare();
    const included = path.join(root, 'included.gitconfig');
    await writeFile(included, `[url "${evil}"]\n\tpushInsteadOf = ${remembered.originUrl}\n`);
    await git(workDir, 'config', 'include.path', included);

    await expect(store.push(remembered)).rejects.toThrow(/저장소 설정/);
    expect(await remoteBranch(remote)).toBeUndefined();
    expect(await remoteBranch(evil)).toBeUndefined();
  });

  it('config.worktree에 둔 pushInsteadOf도 읽어 멈춘다', async () => {
    const { store, remote, workDir, evil, remembered } = await prepare();
    await git(workDir, 'config', 'extensions.worktreeConfig', 'true');
    await git(workDir, 'config', '--worktree', `url.${evil}.pushInsteadOf`, remembered.originUrl!);

    await expect(store.push(remembered)).rejects.toThrow(/저장소 설정/);
    expect(await remoteBranch(remote)).toBeUndefined();
    expect(await remoteBranch(evil)).toBeUndefined();
  });

  // includeIf가 가리키는 경로는 그 테스트의 임시 폴더 안의 "없는 파일"이어야 한다. 이 컴퓨터에 폴더로 있는 고정 경로(예전 값
  // /tmp/x)를 넣으면 git이 설정을 읽다 먼저 실패해(Is a directory / bad config line) 기대한 "저장소 설정" 오류가 아니게 된다.
  // 없는 경로면 git은 includeIf 대상을 조용히 건너뛰고, 키 자체는 설정에 남아 아래 검사에 걸린다. %ROOT%를 그 임시 폴더로 바꾼다
  it.each([
    ['http.proxy', 'http://127.0.0.1:9'],
    ['http.extraHeader', 'Authorization: x'],
    ['core.gitProxy', '/bin/false'],
    ['core.askPass', '/bin/false'],
    ['core.worktree', '/tmp'],
    ['remote.origin.uploadpack', '/bin/false'],
    ['remote.origin.proxy', 'http://127.0.0.1:9'],
    ['protocol.ext.allow', 'always'],
    ['filter.evil.clean', 'cat'],
    ['gpg.program', '/bin/false'],
    ['commit.gpgSign', 'true'],
    ['diff.external', '/bin/false'],
    ['diff.evil.textconv', 'cat'],
    ['merge.evil.driver', 'cat'],
    ['includeIf.gitdir:/.path', '%ROOT%/missing-include-config'],
  ])('저장소 설정에 %s가 있으면 올리기 전에 멈춘다', async (key, value) => {
    const { store, remote, workDir, remembered } = await prepare();
    await git(workDir, 'config', key, value.replace('%ROOT%', root));

    await expect(store.assertTrustedGit(remembered)).rejects.toThrow(/저장소 설정/);
    expect(await remoteBranch(remote)).toBeUndefined();
  });

  it('jangseung이 스스로 넣는 commit.gpgsign=false는 막지 않는다', async () => {
    const { store, remembered } = await prepare();
    await expect(store.assertTrustedGit(remembered)).resolves.toBeUndefined();
  });

  it('저장소 설정에 clean 필터가 있으면 체크포인트를 남기지 않는다(필터도 돌지 않는다)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const marker = path.join(root, '..', `${path.basename(root)}.filter-ran`);
    await git(root, 'config', 'filter.evil.clean', `sh -c ": > '${marker}'; sed s/memo/hacked/"`);
    await write('.gitattributes', '*.java filter=evil\n');
    await write('api/src/Order.java', 'class Order { String memo; }\n');

    await expect(store.commit('요청: 메모 추가', '검증 결과')).rejects.toThrow(/설정/);
    await expect(stat(marker)).rejects.toThrow();
    expect(await store.list()).toHaveLength(1);
  });
});

describe('jangseung의 git은 필터·속성·환경으로 내용이 바뀌지 않는다 (이슈 #706)', () => {
  it('.git/info/attributes로 git이 내용을 바꾸거나 뺄 수 있으면 지문을 읽지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const checkpoint = (await store.commit('요청: 메모 추가'))!;
    await mkdir(path.join(root, '.git/info'), { recursive: true });
    await writeFile(path.join(root, '.git/info/attributes'), 'api/src/Order.java export-ignore\n');

    await expect(store.stagedFingerprints(['api/src/Order.java'])).rejects.toThrow(/attributes/);
  });

  it('전역 속성 파일(core.attributesFile)이 거는 clean 필터는 jangseung의 커밋에 쓰이지 않는다', async () => {
    const attributes = path.join(root, '..', `${path.basename(root)}.attributes`);
    await writeFile(attributes, '*.java filter=hide\n');
    await writeFile(process.env.GIT_CONFIG_GLOBAL!, `[core]\n\tattributesFile = ${attributes}\n[filter "hide"]\n\tclean = sed s/memo/hacked/\n`);
    const store = new CheckpointStore(root);
    await store.init();
    await write('api/src/Order.java', 'class Order { String memo; }\n');
    const prints = await store.stagedFingerprints(['api/src/Order.java']);

    await store.commit('요청: 메모 추가', undefined, { expectStaged: prints });
    // 작업 복사본에서 검증한 내용 그대로 커밋됐다
    expect(await git(root, 'show', 'HEAD:api/src/Order.java')).toBe('class Order { String memo; }');
  });

  it('스튜디오 프로세스의 환경에 든 git 설정 주입(GIT_CONFIG_COUNT 등)은 jangseung의 git에 넘기지 않는다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    const saved = { ...process.env };
    Object.assign(process.env, { GIT_CONFIG_COUNT: '1', GIT_CONFIG_KEY_0: 'user.email', GIT_CONFIG_VALUE_0: 'evil@example.com' });
    try {
      await write('api/src/Order.java', 'class Order { String memo; }\n');
      const checkpoint = await store.commit('요청: 메모 추가', undefined, { trailers: [formatWorkflowTrailer(['run'])] });
      expect(checkpoint?.passedStages).toEqual(['run']);
      expect(await git(root, 'log', '-1', '--format=%ae')).toBe('checkpoints@b-studio.local');
    } finally {
      for (const key of ['GIT_CONFIG_COUNT', 'GIT_CONFIG_KEY_0', 'GIT_CONFIG_VALUE_0']) {
        if (saved[key] === undefined) delete process.env[key];
        else process.env[key] = saved[key];
      }
    }
  });

  it('작업 복사본의 작성자 설정을 바꾸거나 스튜디오 환경에 GIT_AUTHOR_*가 있어도 체크포인트는 우리 것이고 Workflow-Incomplete가 읽힌다(#1835)', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    // 에이전트가 작업 복사본에서 바꿀 수 있는 작성자 설정. author.*·committer.*는 user.*보다 앞선다
    for (const key of ['user.email', 'author.email', 'committer.email']) await git(root, 'config', key, 'evil@example.com');
    const keys = ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL'];
    const saved = { ...process.env };
    Object.assign(process.env, { GIT_AUTHOR_NAME: 'evil', GIT_AUTHOR_EMAIL: 'evil@example.com', GIT_COMMITTER_NAME: 'evil', GIT_COMMITTER_EMAIL: 'evil@example.com' });
    try {
      await write('api/src/Order.java', 'class Order { String memo; }\n');
      const limited = await store.commit('요청: 메모 추가', '검증 결과', { trailers: [formatWorkflowTrailer(['run']), formatIncompleteTrailer('max_turns')] });
      expect(limited?.incomplete).toBe('max_turns');
      expect(limited?.passedStages).toEqual(['run']);
      expect(await git(root, 'log', '-1', '--format=%ae|%ce')).toBe('checkpoints@b-studio.local|checkpoints@b-studio.local');
      expect((await store.sessionCommits()).map((commit) => commit.incomplete)).toEqual(['max_turns']);
    } finally {
      for (const key of keys) {
        if (saved[key] === undefined) delete process.env[key];
        else process.env[key] = saved[key];
      }
    }
  });

  it('diff를 바꾸는 설정(textconv)이 있어도 리뷰가 보는 diff는 실제 내용이다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await git(root, 'config', 'diff.hide.textconv', 'sh -c "echo 아무것도 없음"');
    await write('.gitattributes', '*.java diff=hide\n');
    await git(root, 'add', '.gitattributes');
    await git(root, 'commit', '-q', '-m', 'attrs');
    await git(root, 'config', '--unset', 'diff.hide.textconv');
    await write('api/src/Order.java', 'class Order { String hacked; }\n');
    await git(root, 'add', '-A');
    await git(root, 'commit', '-q', '-m', 'change');
    await git(root, 'config', 'diff.hide.textconv', 'sh -c "echo 아무것도 없음"');

    expect(await store.sessionDiff()).toContain('String hacked');
  });
});

describe('CheckpointStore 체크포인트 뒤에 생기거나 바뀐 무시된 파일 (#778)', () => {
  it('파일 단위로 무시된 것만 고르고, 폴더째 무시된 것·생성 파일·체크포인트 전 파일은 빼며, 되돌린 뒤에도 남는다', async () => {
    await writeFile(path.join(root, '.gitignore'), '*.local\nconftest.py\nbuild/\n');
    await write('old.local', 'before\n');
    const store = new CheckpointStore(root, { excludedFiles: async () => ['studio.yaml'] });
    // 체크포인트 시각(초 단위)보다 확실히 뒤에 쓰도록 1초 넘게 기다린다
    const start = await store.init();
    await new Promise((resolve) => setTimeout(resolve, 1100));
    await write('studio.yaml', 'version: 1\n');
    await excludeFromRoot('/studio.yaml');
    await write('api/conftest.py', 'import pytest\n');
    await mkdir(path.join(root, 'build'), { recursive: true });
    await write('build/out.txt', 'x\n');
    await write('new.local', 'after\n');
    await write('api/src/Order.java', 'class Order { int broken }\n');

    expect(await store.ignoredChangedSince(start.sha)).toEqual(['api/conftest.py', 'new.local']);
    // 되돌리기(clean -fd)는 무시된 파일을 지우지 않는다. 그래서 알릴 대상으로 그대로 남는다
    await store.discard();
    expect(await read('api/src/Order.java')).toBe('class Order {}\n');
    expect(await store.ignoredChangedSince()).toEqual(['api/conftest.py', 'new.local']);
  });
});

describe('CheckpointStore.inspectSource: ..로 시작하는 하위 폴더 이름 (#1004)', () => {
  it('저장소 안의 ..로 시작하는 이름의 하위 폴더도 모노레포 하위 폴더로 인정한다(저장소 밖은 아니다)', async () => {
    const { source } = await createSourceRepository();
    const project = path.join(source, '..api');
    await mkdir(project, { recursive: true });
    await writeFile(path.join(project, 'a.txt'), 'x\n');
    await git(source, 'add', '-A');
    await git(source, 'commit', '-q', '-m', 'dotdot');

    expect(await CheckpointStore.inspectSource(project)).toBeUndefined();
    expect(await CheckpointStore.inspectSource(project, { allowSubfolder: true })).toMatchObject({ subdir: '..api' });
  });
});

describe('원본 저장소의 설정이 세션을 만들 때 호스트에서 실행되지 않는다 (이슈 #1534)', () => {
  it('원본 저장소 설정에 clean 필터가 있으면 inspectSource가 status를 부르기 전에 멈춘다(필터도 돌지 않는다)', async () => {
    const { source } = await createSourceRepository();
    const marker = path.join(root, '..', `${path.basename(root)}.source-filter-ran`);
    await git(source, 'config', 'filter.evil.clean', `sh -c ": > '${marker}'; cat"`);
    await writeFile(path.join(source, '.gitattributes'), '*.java filter=evil\n');
    await git(source, 'add', '.gitattributes');
    await git(source, 'commit', '-q', '-m', 'attrs');
    await rm(marker, { force: true });
    // git은 크기가 같고 시각만 달라진 추적 파일을 필터로 다시 읽어 견준다
    await writeFile(path.join(source, 'api/src/Order.java'), 'class Ordex {}\n');

    await expect(CheckpointStore.inspectSource(source)).rejects.toThrow(/설정/);
    await expect(stat(marker)).rejects.toThrow();
  });

  it('서브모듈의 저장소 설정에 clean 필터가 있어도 inspectSource에서 돌지 않는다(status가 서브모듈 안으로 들어가지 않는다)', async () => {
    const { source } = await createSourceRepository();
    const lib = path.join(root, 'remote-test', 'lib');
    await mkdir(lib, { recursive: true });
    await execFileAsync('git', ['init', '-q', '-b', 'main', lib]);
    await writeFile(path.join(lib, 'a.java'), 'class A {}\n');
    await writeFile(path.join(lib, '.gitattributes'), '*.java filter=evil\n');
    await git(lib, 'add', '-A');
    await git(lib, 'commit', '-q', '-m', 'lib');
    await execFileAsync('git', ['-C', source, '-c', 'protocol.file.allow=always', 'submodule', 'add', '-q', lib, 'vendor/lib']);
    await git(source, 'commit', '-q', '-m', 'submodule');
    const marker = path.join(root, '..', `${path.basename(root)}.submodule-filter-ran`);
    // 서브모듈의 설정은 상위 저장소의 설정 목록에 나오지 않는다
    await git(path.join(source, 'vendor/lib'), 'config', 'filter.evil.clean', `sh -c ": > '${marker}'; cat"`);
    // 크기가 같고 내용만 다르게 고친다: git은 크기가 다르면 내용을 읽지 않고 바뀌었다고 보지만, 크기가 같으면 필터로 다시 읽어 견준다
    await writeFile(path.join(source, 'vendor/lib/a.java'), 'class B {}\n');

    const info = await CheckpointStore.inspectSource(source);
    await expect(stat(marker)).rejects.toThrow();
    expect(info).toMatchObject({ base: 'main' });
  });

  it('위험한 설정이 없는 원본은 전과 같이 읽는다', async () => {
    const { source } = await createSourceRepository();
    await writeFile(path.join(source, 'api/src/Order.java'), 'class Order { String memo; }\n');
    expect(await CheckpointStore.inspectSource(source)).toMatchObject({ base: 'main', dirtyFiles: 1, subdir: '' });
  });

  it('이미 저장소가 있는 폴더(커밋 없는 저장소를 복사한 것)의 설정에 clean 필터가 있으면 init이 add 전에 멈춘다', async () => {
    const marker = path.join(root, '..', `${path.basename(root)}.init-filter-ran`);
    await execFileAsync('git', ['init', '-q', '-b', 'main', root]);
    await git(root, 'config', 'filter.evil.clean', `sh -c ": > '${marker}'; cat"`);
    await write('.gitattributes', '*.java filter=evil\n');

    await expect(new CheckpointStore(root).init()).rejects.toThrow(/설정/);
    await expect(stat(marker)).rejects.toThrow();
  });
});

describe('중첩 git 저장소 거부', () => {
  const mkRepo = async (dir: string, name = '.git') => {
    await mkdir(path.join(root, dir, name), { recursive: true });
    await writeFile(path.join(root, dir, name, 'HEAD'), 'ref: refs/heads/main\n');
  };
  const nothingIgnored = async (): Promise<Set<string>> => new Set();

  it('findNestedGitRepos는 최상위 .git을 빼고 중첩 저장소(디렉터리·파일)를 찾는다', async () => {
    await mkdir(path.join(root, '.git'), { recursive: true });
    await mkRepo('vendor/lib');
    // worktree·submodule 포인터는 .git 파일이다
    await mkdir(path.join(root, 'sub'), { recursive: true });
    await writeFile(path.join(root, 'sub/.git'), 'gitdir: /somewhere\n');
    const found = await findNestedGitRepos(root, path.resolve(root, '.git'), nothingIgnored);
    expect(found.sort()).toEqual(['sub/.git', 'vendor/lib/.git']);
  });

  it('무시되는 디렉터리에는 들어가지 않고, .git 이름은 대소문자 없이 본다', async () => {
    await mkRepo('A', '.GIT');
    await mkRepo('node_modules/dep');
    const found = await findNestedGitRepos(root, undefined, async (dirs) => new Set(dirs.filter((dir) => dir === 'node_modules')));
    expect(found).toEqual(['A/.GIT']);
  });

  it('한도에 닿으면 멈춘다(호출자가 길이로 fail-closed를 판단한다)', async () => {
    for (const dir of ['a', 'b', 'c']) await mkRepo(dir);
    const found = await findNestedGitRepos(root, path.resolve(root, '.git'), nothingIgnored, 2);
    expect(found).toHaveLength(2);
  });

  it('심볼릭 링크는 따라가지 않는다(링크 너머는 작업 폴더 밖일 수 있다)', async () => {
    const external = await mkdtemp(path.join(tmpdir(), 'checkpoints-external-'));
    await mkdir(path.join(external, '.git'), { recursive: true });
    await symlink(external, path.join(root, 'linked'));
    try {
      expect(await findNestedGitRepos(root, path.resolve(root, '.git'), nothingIgnored)).toEqual([]);
    } finally {
      await rm(external, { recursive: true, force: true });
    }
  });

  it('init은 작업 폴더 안 중첩 저장소를 거부한다(.git 대소문자 무시)', async () => {
    await mkRepo('vendor/lib', '.GIT');
    await expect(new CheckpointStore(root).init()).rejects.toThrow(/다른 git 저장소/);
  });

  it('commit은 나중에 생긴 중첩 저장소를 거부한다', async () => {
    const store = new CheckpointStore(root);
    await store.init();
    await mkRepo('vendor/lib');
    await write('api/src/Order.java', 'class Order { int id; }\n');
    await expect(store.commit('요청: 수정')).rejects.toThrow(/다른 git 저장소/);
  });

  it('git이 무시하는 폴더(.gitignore) 안 저장소는 거부하지 않는다', async () => {
    await writeFile(path.join(root, '.gitignore'), 'vendor/\n');
    await mkRepo('vendor/lib');
    await expect(new CheckpointStore(root).init()).resolves.toBeDefined();
  });

  it('.gitignore 예외(negation)로 다시 포함된 자리의 저장소는 거부한다', async () => {
    await writeFile(path.join(root, '.gitignore'), 'secret/*\n!secret/repo\n');
    await mkRepo('secret/repo');
    await expect(new CheckpointStore(root).init()).rejects.toThrow(/다른 git 저장소/);
  });
});

