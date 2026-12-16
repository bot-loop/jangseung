import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { preflightClaudeCode } from '@jangseung/agent';
import type { LoadedProject } from '@jangseung/spec';
import { describe, expect, it } from 'vitest';
import { fakeClaudeCli } from '../../../../packages/agent/src/fake-claude-cli';
import { StudioError } from './errors';
import {
  allowedBackends,
  annotateAllMustHavesPrefill,
  annotateWithIssue,
  assertBackendReady,
  assertResumableBackend,
  buildChecklistAddendum,
  buildChecklistTestEvidence,
  buildExportChecks,
  turnLimitedCommits,
  buildMatrixTestRunRows,
  buildRequirementTestRunEvidence,
  gateReportNotFoundEntry,
  cliModelOverride,
  parseIssueInput,
  parseIssueList,
  reviewerChoice,
  resolveSessionBackend,
  selfCheckMode,
  sessionBackend,
  type StoredTestRun,
  type TestServiceView,
} from './sessions';

function testService(overrides: Partial<TestServiceView> = {}): TestServiceView {
  return {
    service: 'api',
    template: 'spring-boot',
    running: false,
    supported: true,
    counts: { pass: 0, fail: 0, skip: 0, notRun: 0 },
    rows: [],
    ...overrides,
  };
}

describe('parseIssueInput', () => {
  it('생략은 undefined, 1~10,000,000 정수만 받고 나머지는 400으로 거부한다', () => {
    expect(parseIssueInput(undefined)).toBeUndefined();
    expect(parseIssueInput(null)).toBeUndefined();
    expect(parseIssueInput('')).toBeUndefined();
    expect(parseIssueInput(57)).toBe(57);
    expect(parseIssueInput(10_000_000)).toBe(10_000_000);

    for (const bad of [0, -1, 1.5, 10_000_001, Number.NaN, Infinity, '57', true]) {
      expect(() => parseIssueInput(bad)).toThrow(StudioError);
    }
  });
});

describe('parseIssueList', () => {
  it('단수 issue와 배열 issues를 합치고 중복을 없앤다', () => {
    expect(parseIssueList({ issue: 57 })).toEqual([57]);
    expect(parseIssueList({ issues: [57, 58, 57] })).toEqual([57, 58]);
    expect(parseIssueList({ issue: 57, issues: [58, 57] })).toEqual([57, 58]);
    expect(parseIssueList({ issues: [] })).toEqual([]);
    // 입력이 아예 없으면 undefined라 부르는 쪽이 기본값을 쓸지 정한다
    expect(parseIssueList({})).toBeUndefined();
  });

  it('잘못된 값은 400으로 거부한다', () => {
    expect(() => parseIssueList({ issues: '57' })).toThrow('issues는 이슈 번호 배열이어야 합니다');
    for (const bad of [{ issues: [0] }, { issues: [1.5] }, { issues: ['57'] }, { issue: 0 }]) {
      expect(() => parseIssueList(bad)).toThrow(StudioError);
    }
  });
});

describe('annotateWithIssue · annotateAllMustHavesPrefill(ADR-092)', () => {
  const requirement = { id: 'R7', title: '로그인 API' };

  it('발행된 이슈 번호가 있으면 "[R7] 제목" 뒤에 "(#12)"를 붙인다', () => {
    const prefill = '[R7] 로그인 API\n\n인수 조건:\n- a';
    expect(annotateWithIssue(prefill, requirement, 12)).toBe('[R7] 로그인 API (#12)\n\n인수 조건:\n- a');
  });

  it('이슈 번호가 없으면 그대로 둔다', () => {
    const prefill = '[R7] 로그인 API\n\n인수 조건:\n- a';
    expect(annotateWithIssue(prefill, requirement, undefined)).toBe(prefill);
  });

  it('allMustHavesPrefill의 목록 줄마다 발행된 요구사항만 이슈 번호를 붙인다', () => {
    const base = '다음 필수(must) 요구사항을 모두 구현해 주세요.\n\n- [R7] 로그인 API\n- [R8] 목록 API';
    const annotated = annotateAllMustHavesPrefill(
      base,
      [
        { id: 'R7', title: '로그인 API', kind: 'api', priority: 'must', acceptance: ['a'] },
        { id: 'R8', title: '목록 API', kind: 'api', priority: 'must', acceptance: ['a'] },
      ],
      { R7: 12 },
    );
    expect(annotated).toContain('- [R7] 로그인 API (#12)');
    expect(annotated).toContain('- [R8] 목록 API');
    expect(annotated).not.toContain('R8] 목록 API (#');
  });
});

describe('턴 상한에서 남긴 체크포인트를 올리기 전에 알린다(ADR-131 덧붙임)', () => {
  const commit = (shortSha: string, extra: { incomplete?: 'max_turns'; verify?: 'light' | 'docs'; passedStages?: ('run' | 'test')[] } = { passedStages: ['run', 'test'] }) => ({
    shortSha,
    subject: `요청 ${shortSha}`,
    ...extra,
  });
  const base = { issues: [], missing: [], uncheckpointed: 0, running: false };

  it('턴 상한에서 남긴 체크포인트가 없으면 줄을 만들지 않는다', () => {
    const turnLimited = turnLimitedCommits([commit('aaaaaaa'), commit('bbbbbbb')]);
    expect(turnLimited).toEqual({ commits: [], finishedAfter: 0 });
    expect(buildExportChecks({ ...base, turnLimited }).some((check) => check.id === 'turn_limit')).toBe(false);
    expect(buildExportChecks(base).some((check) => check.id === 'turn_limit')).toBe(false);
  });

  it('가장 최근의 것이 턴 상한에서 남긴 체크포인트면 확인이 필요하다고 알린다', () => {
    const turnLimited = turnLimitedCommits([commit('aaaaaaa'), commit('516fe67', { incomplete: 'max_turns', passedStages: ['run', 'test'] })]);
    expect(turnLimited).toEqual({ commits: [{ shortSha: '516fe67', subject: '요청 516fe67' }], finishedAfter: 0 });
    const check = buildExportChecks({ ...base, turnLimited }).find((entry) => entry.id === 'turn_limit')!;
    expect(check.ok).toBe(false);
    expect(check.detail).toContain('516fe67');
    expect(check.detail).toContain('끝까지 간 요청이 없습니다');
  });

  it('그 뒤에 끝까지 간 요청이 있으면 확인하지 못함으로 낮추고 건수를 적는다', () => {
    const turnLimited = turnLimitedCommits([
      commit('516fe67', { incomplete: 'max_turns', passedStages: ['run', 'test'] }),
      commit('ccccccc'),
      commit('ddddddd'),
    ]);
    expect(turnLimited.finishedAfter).toBe(2);
    const check = buildExportChecks({ ...base, turnLimited }).find((entry) => entry.id === 'turn_limit')!;
    expect(check.ok).toBe('unknown');
    expect(check.detail).toContain('끝까지 간 요청이 2건');
    expect(check.detail).toContain('확인하지 못합니다');
  });

  it('문서 체크포인트와 게이트 기록이 없는 커밋은 끝까지 간 요청으로 세지 않는다', () => {
    const turnLimited = turnLimitedCommits([
      commit('516fe67', { incomplete: 'max_turns', passedStages: ['run', 'test'] }),
      commit('d0c5aaa', { verify: 'docs', passedStages: [] }),
      commit('1oca1aa', {}),
    ]);
    expect(turnLimited.finishedAfter).toBe(0);
    expect(buildExportChecks({ ...base, turnLimited }).find((entry) => entry.id === 'turn_limit')!.ok).toBe(false);
  });

  it('여러 번 닿았으면 모두 적고, 마지막 것 뒤만 센다', () => {
    const turnLimited = turnLimitedCommits([
      commit('1111111', { incomplete: 'max_turns', passedStages: ['run'] }),
      commit('2222222'),
      commit('3333333', { incomplete: 'max_turns', passedStages: ['run'] }),
    ]);
    expect(turnLimited.commits.map((entry) => entry.shortSha)).toEqual(['1111111', '3333333']);
    expect(turnLimited.finishedAfter).toBe(0);
    expect(buildExportChecks({ ...base, turnLimited }).find((entry) => entry.id === 'turn_limit')!.detail).toContain('1111111, 3333333');
  });
});

describe('buildExportChecks', () => {
  it('이슈 연결·원격 이슈 상태·누락 단계·체크포인트 밖 변경·진행 상태를 확인 목록으로 만든다', () => {
    const checks = buildExportChecks({
      issues: [57],
      issueLookups: [{ issue: 57, lookup: { ok: true, state: 'open', title: 'PR 미리보기' } }],
      missing: [{ shortSha: 'aaaaaaa', subject: '배송 메모 추가', stages: ['test', 'review'] }],
      uncheckpointed: 2,
      running: false,
    });

    expect(checks.map((check) => [check.id, check.ok])).toEqual([
      ['issue_linked', true],
      ['issue_open', true],
      ['stages_passed', false],
      ['uncheckpointed_changes', false],
      ['running', true],
    ]);
    expect(checks.find((check) => check.id === 'issue_open')?.detail).toContain('PR 미리보기');
    expect(checks.find((check) => check.id === 'stages_passed')?.detail).toBe('필수 단계 기록이 없는 커밋 1개가 있습니다');
  });

  it('여러 이슈를 이어 붙여 보여 준다', () => {
    const checks = buildExportChecks({
      issues: [57, 58],
      issueLookups: [
        { issue: 57, lookup: { ok: true, state: 'open', title: '미리보기' } },
        { issue: 58, lookup: { ok: true, state: 'closed', title: '작업 분해' } },
      ],
      missing: [],
      uncheckpointed: 0,
      running: false,
    });

    expect(checks.find((check) => check.id === 'issue_linked')?.detail).toBe('#57, #58 이슈를 PR에 연결합니다');
    // 하나라도 닫혀 있으면 false. 닫힌 이슈만 짚어 보여주고(열려 있는 이슈까지 나열하지 않는다), 문제를 묻지 않는다
    expect(checks.find((check) => check.id === 'issue_open')?.ok).toBe(false);
    expect(checks.find((check) => check.id === 'issue_open')?.detail).toBe('닫힘: #58 작업 분해');
  });

  it('많은 이슈가 모두 열려 있으면 하나씩 늘어놓지 않고 개수로 요약한다', () => {
    const issues = Array.from({ length: 19 }, (_, index) => index + 1);
    const checks = buildExportChecks({
      issues,
      issueLookups: issues.map((issue) => ({ issue, lookup: { ok: true, state: 'open', title: `요구사항 ${issue}` } })),
      missing: [],
      uncheckpointed: 0,
      running: false,
    });

    expect(checks.find((check) => check.id === 'issue_linked')?.detail).toBe(`이슈 19개를 PR에 연결합니다: ${issues.map((n) => `#${n}`).join(', ')}`);
    expect(checks.find((check) => check.id === 'issue_open')).toMatchObject({ ok: true, detail: '연결한 이슈 19개 모두 열려 있습니다' });
  });

  it('많은 이슈 중 일부가 닫혀 있으면 닫힌 이슈만 짚어 보여준다', () => {
    const issues = Array.from({ length: 19 }, (_, index) => index + 1);
    const checks = buildExportChecks({
      issues,
      issueLookups: issues.map((issue) => ({ issue, lookup: { ok: true, state: issue === 7 ? 'closed' : 'open', title: `요구사항 ${issue}` } })),
      missing: [],
      uncheckpointed: 0,
      running: false,
    });

    expect(checks.find((check) => check.id === 'issue_open')).toMatchObject({ ok: false, detail: '닫힘: #7 요구사항 7' });
  });

  it('원격 이슈 조회에 실패하면 unknown과 이유로 두고 막지 않는다', () => {
    const checks = buildExportChecks({
      issues: [57],
      issueLookups: [{ issue: 57, lookup: { ok: false, error: 'JANGSEUNG_GITHUB_TOKEN 토큰이 없어 이슈를 확인할 수 없습니다' } }],
      missing: [],
      uncheckpointed: 0,
      running: true,
    });

    const open = checks.find((check) => check.id === 'issue_open')!;
    expect(open.ok).toBe('unknown');
    expect(open.detail).toContain('JANGSEUNG_GITHUB_TOKEN');
    expect(checks.find((check) => check.id === 'stages_passed')?.ok).toBe(true);
    expect(checks.find((check) => check.id === 'running')?.ok).toBe(false);
  });

  it('이슈 번호가 없으면 확인할 이슈가 없다고 알린다', () => {
    const checks = buildExportChecks({ issues: [], missing: [], uncheckpointed: 0, running: false });

    expect(checks.find((check) => check.id === 'issue_linked')).toMatchObject({ ok: false });
    expect(checks.find((check) => check.id === 'issue_open')).toMatchObject({ ok: 'unknown' });
  });

  it('이미 발행한 추적 이슈가 있으면 PR을 만들 때 그 본문을 갱신한다고 예고만 한다(미리보기는 원격에 쓰지 않는다)', () => {
    const checks = buildExportChecks({ issues: [], missing: [], uncheckpointed: 0, running: false, trackingIssue: 19 });

    expect(checks.find((check) => check.id === 'tracking_issue_refresh')).toMatchObject({ ok: true, detail: expect.stringContaining('#19') });
  });

  it('추적 이슈를 아직 발행하지 않았으면 안내하지 않는다', () => {
    const checks = buildExportChecks({ issues: [], missing: [], uncheckpointed: 0, running: false });

    expect(checks.find((check) => check.id === 'tracking_issue_refresh')).toBeUndefined();
  });
});

describe('buildChecklistAddendum(PR 본문에 올리기 전 점검 요약을 덧붙인다, 56번 버그)', () => {
  it('통과 수와 항목별 한 줄 이유를 적는다', () => {
    const addendum = buildChecklistAddendum({
      score: { passed: 8, total: 9 },
      items: [
        { id: 'tests', title: '테스트', status: 'pass', reason: '모두 통과했습니다' },
        { id: 'worktree', title: '작업 트리·원격', status: 'fail', reason: '아직 원격 브랜치에 올리지 않았습니다' },
      ],
    });

    expect(addendum).toContain('## 올리기 전 점검 8/9 통과');
    expect(addendum).toContain('- ✓ 테스트: 모두 통과했습니다');
    expect(addendum).toContain('- ✗ 작업 트리·원격: 아직 원격 브랜치에 올리지 않았습니다');
  });

  it('건너뛴 항목이 있으면 머리글에 그 수를 함께 적는다(이슈 #720)', () => {
    const addendum = buildChecklistAddendum({
      score: { passed: 1, total: 1 },
      items: [
        { id: 'tests', title: '테스트', status: 'pass', reason: '모두 통과했습니다' },
        { id: 'requirements', title: '요구사항', status: 'skip', reason: 'docs/requirements.md가 없어 건너뜁니다.' },
      ],
    });

    expect(addendum).toContain('## 올리기 전 점검 1/1 통과 · 건너뜀 1');
  });

  it('항목이 없어도(score 0/0) 머리글만 남긴다', () => {
    const addendum = buildChecklistAddendum({ score: { passed: 0, total: 0 }, items: [] });
    expect(addendum).toContain('## 올리기 전 점검 0/0 통과');
  });
});

describe('세션 백엔드', () => {
  it('서버 모드는 기본값이고, JANGSEUNG_BACKENDS가 허용 목록을 넓힌다. 목록 밖은 400으로 거부한다', () => {
    const env = { JANGSEUNG_MODE: 'api' };
    // 아무것도 설정하지 않으면 서버 모드 하나뿐이라 지금과 같다
    expect([...allowedBackends('api', env)]).toEqual(['api']);
    expect(resolveSessionBackend(undefined, env)).toBe('api');
    expect(() => resolveSessionBackend('claude-code', env)).toThrow(StudioError);

    const withList = { JANGSEUNG_MODE: 'api', JANGSEUNG_BACKENDS: 'claude-code,commandcode,opencode' };
    expect([...allowedBackends('api', withList)].sort()).toEqual(['api', 'claude-code', 'commandcode', 'opencode']);
    expect(resolveSessionBackend('commandcode', withList)).toBe('commandcode');
    expect(resolveSessionBackend('opencode', withList)).toBe('opencode');
    // 요청이 없으면 여전히 서버 모드(계획 기본·통합 세션)
    expect(resolveSessionBackend(undefined, withList)).toBe('api');
    expect(() => resolveSessionBackend('codex', withList)).toThrow(/쓸 수 없는 백엔드/);
    // 목록에 모르는 값이 있으면 서버 설정 오류로 거부한다
    expect(() => allowedBackends('api', { JANGSEUNG_MODE: 'api', JANGSEUNG_BACKENDS: 'anthropic' })).toThrow(/JANGSEUNG_BACKENDS/);
  });

  it('demo 서버에서는 백엔드를 고를 수 없다', () => {
    expect(resolveSessionBackend(undefined, { JANGSEUNG_MODE: 'demo' })).toBe('demo');
    expect(() => resolveSessionBackend('api', { JANGSEUNG_MODE: 'demo' })).toThrow(/데모/);
  });

  it('레거시 기록(backend 없음)은 mode를 백엔드로 읽는다', () => {
    expect(sessionBackend({ mode: 'claude-code' })).toBe('claude-code');
    expect(sessionBackend({ mode: 'api', backend: 'codex' })).toBe('codex');
  });

  it('CLI 백엔드는 세션을 만들기 전에 로그인을 확인하고, 실패하면 이유와 함께 거부한다', async () => {
    const ready = {
      claudeCode: async () => ({ ok: true as const }),
      codex: async () => ({ ok: true as const }),
      commandCode: async () => ({ ok: true as const }),
      openCode: async () => ({ ok: true as const }),
    };
    await expect(assertBackendReady('claude-code', '/x', ready)).resolves.toBeUndefined();
    await expect(assertBackendReady('codex', '/x', ready)).resolves.toBeUndefined();
    await expect(assertBackendReady('commandcode', '/x', ready)).resolves.toBeUndefined();
    await expect(assertBackendReady('opencode', '/x', ready)).resolves.toBeUndefined();
    // api는 CLI가 아니라 확인하지 않는다(preflight를 주지 않아도 통과)
    await expect(assertBackendReady('api', '/x', {})).resolves.toBeUndefined();

    const fail = { codex: async () => ({ ok: false as const, reason: '로그인이 필요합니다' }) };
    await expect(assertBackendReady('codex', '/x', fail)).rejects.toThrow('로그인이 필요합니다');
    // OpenCode도 로그인 확인에 실패하면 세션을 만들지 않고 이유와 함께 거부한다
    await expect(assertBackendReady('opencode', '/x', { openCode: async () => ({ ok: false as const, reason: 'opencode CLI가 없습니다' }) })).rejects.toThrow(
      /로컬 OpenCode를 쓸 수 없습니다: opencode CLI가 없습니다/,
    );
  });

  it('claude-code 로그인 확인은 원본 프로젝트 폴더가 아니라 빈 임시 폴더에서 돌고 끝나면 지운다(#1845)', async () => {
    // 저장소의 .claude/settings.json(apiKeyHelper·env)이 `claude auth status`의 로그인 판단을 바꾸지 못하게 한다
    const project = realpathSync(mkdtempSync(path.join(tmpdir(), 'b-studio-assert-ready-')));
    try {
      mkdirSync(path.join(project, '.claude'));
      writeFileSync(path.join(project, '.claude', 'settings.json'), JSON.stringify({ apiKeyHelper: 'echo planted' }));
      const fake = fakeClaudeCli();
      await assertBackendReady('claude-code', project, { claudeCode: (input) => preflightClaudeCode({ ...fake.cli, ...input }) });
      const log = fake.authLog();
      expect(log.cwd).not.toBe(project);
      expect(log.cwd.startsWith(`${project}${path.sep}`)).toBe(false);
      expect(log.cwdEntries).toEqual([]);
      expect(existsSync(log.cwd)).toBe(false);
    } finally {
      rmSync(project, { recursive: true, force: true });
    }
  });
});

describe('세션 이어서 하기의 백엔드 확인', () => {
  it('지금 서버가 허용하는 백엔드면 그 백엔드로 이어 간다', () => {
    expect(assertResumableBackend({ mode: 'api', backend: 'claude-code' }, 'api', { JANGSEUNG_BACKENDS: 'claude-code' })).toBe('claude-code');
    // backend가 없는 옛 기록은 만들 때의 서버 모드로 본다
    expect(assertResumableBackend({ mode: 'api' }, 'api', {})).toBe('api');
  });

  it('허용하지 않는 백엔드로 만든 세션은 이어서 돌리지 않는다(예: 개인 PC의 claude-code 세션을 API 모드 공유 서버에서)', () => {
    expect(() => assertResumableBackend({ mode: 'claude-code' }, 'api', {})).toThrow(/claude-code 백엔드로 만들었는데/);
    expect(() => assertResumableBackend({ mode: 'api', backend: 'codex' }, 'api', { JANGSEUNG_BACKENDS: 'claude-code' })).toThrow(/JANGSEUNG_BACKENDS/);
    // 데모 세션은 데모 서버에서만
    expect(() => assertResumableBackend({ mode: 'demo' }, 'api', {})).toThrow();
  });
});

describe('세션 백엔드 확정은 두 번 불러도 같다', () => {
  it('데모 서버에서 라우트가 확정한 demo를 createSession이 다시 확정해도 통과한다', () => {
    const env = { JANGSEUNG_MODE: 'demo' };
    const first = resolveSessionBackend(undefined, env);
    expect(first).toBe('demo');
    expect(resolveSessionBackend(first, env)).toBe('demo');
    // 데모 서버에서 다른 백엔드는 여전히 거부한다
    expect(() => resolveSessionBackend('claude-code', env)).toThrow(/데모 모드에서는/);
  });

  it('다른 서버 모드에서도 확정한 값을 다시 확정하면 같은 값이다', () => {
    for (const mode of ['api', 'claude-code', 'codex', 'commandcode', 'opencode']) {
      const env = { JANGSEUNG_MODE: mode };
      expect(resolveSessionBackend(resolveSessionBackend(undefined, env), env)).toBe(mode);
    }
  });
});

describe('AI 리뷰 모델 고르기(#1452)', () => {
  const fakeProject = (models?: { review?: string }): LoadedProject => ({ spec: { name: 'orders', models } }) as unknown as LoadedProject;

  it('리뷰마다 고른 리뷰어(모델 레지스트리 id)가 설정보다 먼저다', () => {
    expect(reviewerChoice(fakeProject({ review: 'opus' }), 'claude-code', 'gpt-5', { JANGSEUNG_REVIEW_MODEL: 'haiku' })).toEqual({ via: 'registry', model: 'gpt-5' });
  });

  it('studio.yaml의 models.review가 환경 변수보다 먼저고, 세션 백엔드의 뜻으로 넘긴다', () => {
    const env = { JANGSEUNG_REVIEW_MODEL: 'haiku' };
    expect(reviewerChoice(fakeProject({ review: ' opus ' }), 'claude-code', undefined, env)).toEqual({ via: 'claude-code', model: 'opus' });
    expect(reviewerChoice(fakeProject({ review: 'claude-opus-5' }), 'api', undefined, env)).toEqual({ via: 'registry', model: 'claude-opus-5' });
  });

  it('studio.yaml에 없으면 환경 변수를 쓴다', () => {
    expect(reviewerChoice(fakeProject(), 'claude-code', undefined, { JANGSEUNG_REVIEW_MODEL: 'haiku' })).toEqual({ via: 'claude-code', model: 'haiku' });
  });

  it('아무것도 없으면 지금과 같다(claude-code는 CLI 기본 모델, api는 라우터, 그 밖은 리뷰 경로 없음)', () => {
    expect(reviewerChoice(fakeProject(), 'claude-code', undefined, {})).toEqual({ via: 'claude-code' });
    expect(reviewerChoice(fakeProject(), 'api', undefined, {})).toEqual({ via: 'api-route' });
    expect(reviewerChoice(fakeProject(), 'codex', undefined, {})).toBeUndefined();
  });

  it('한 번만 묻는 경로가 없는 백엔드에서는 설정이 있어도 리뷰 경로를 만들지 않는다(지금과 같음)', () => {
    expect(reviewerChoice(fakeProject({ review: 'opus' }), 'codex', undefined, {})).toBeUndefined();
  });
});

describe('cliModelOverride(CLI 러너에 넘길 모델)', () => {
  it('대화에서 고른 모델(별칭·id)을 그대로 넘긴다', () => {
    expect(cliModelOverride('opus')).toBe('opus');
    expect(cliModelOverride(' sonnet ')).toBe('sonnet');
  });

  it('고르지 않았거나(undefined) 작업 분해 레인의 기록용 id(local-cli:...)는 넘기지 않는다(환경 변수로 떨어진다)', () => {
    expect(cliModelOverride(undefined)).toBeUndefined();
    expect(cliModelOverride('')).toBeUndefined();
    expect(cliModelOverride('local-cli:claude-code:sonnet')).toBeUndefined();
  });
});

describe('자가 확인 범위(JANGSEUNG_SELF_CHECK)', () => {
  it('설정하지 않으면 lean(ADR-064), full을 주면 이전 동작이다', () => {
    expect(selfCheckMode({})).toBe('lean');
    expect(selfCheckMode({ JANGSEUNG_SELF_CHECK: '' })).toBe('lean');
    expect(selfCheckMode({ JANGSEUNG_SELF_CHECK: ' lean ' })).toBe('lean');
    expect(selfCheckMode({ JANGSEUNG_SELF_CHECK: 'full' })).toBe('full');
  });

  it('모르는 값은 조용히 full로 떨어뜨리지 않고 설정 오류로 알린다', () => {
    expect(() => selfCheckMode({ JANGSEUNG_SELF_CHECK: 'LEAN' })).toThrow(StudioError);
    expect(() => selfCheckMode({ JANGSEUNG_SELF_CHECK: 'on' })).toThrow(/full 또는 lean/);
  });
});

function testRow(overrides: Partial<TestServiceView['rows'][number]> = {}): TestServiceView['rows'][number] {
  return {
    file: 'OrderTest.java',
    framework: 'junit' as TestServiceView['rows'][number]['framework'],
    suitePath: [],
    name: 'ok',
    displayName: 'ok',
    line: 1,
    skipped: false,
    requirementIds: [],
    status: 'pass',
    ...overrides,
  };
}

describe('buildChecklistTestEvidence(테스트 탭 실행을 "올리기 전 점검" 증거로, 버그 리포트)', () => {
  const head = 'abc123';

  it('HEAD와 같은 체크포인트에서 돈 실행이고 커밋하지 않은 변경이 없으면 matchesHead가 참이다', () => {
    const services = [testService({ service: 'api', lastRunSha: head, lastRunAt: '2026-01-01T09:17:00.000Z', counts: { pass: 31, fail: 0, skip: 0, notRun: 0 } })];
    const evidence = buildChecklistTestEvidence(services, head, 0);
    expect(evidence).toEqual([{ service: 'api', matchesHead: true, counts: { pass: 31, fail: 0, skip: 0, notRun: 0 }, at: '2026-01-01T09:17:00.000Z' }]);
  });

  it('체크포인트 SHA가 다르면 matchesHead가 거짓이다', () => {
    const services = [testService({ service: 'api', lastRunSha: 'def456', counts: { pass: 31, fail: 0, skip: 0, notRun: 0 } })];
    expect(buildChecklistTestEvidence(services, head, 0)[0]!.matchesHead).toBe(false);
  });

  it('체크포인트는 같아도 커밋하지 않은 변경이 있으면 matchesHead가 거짓이다(그 사이 코드가 바뀌었을 수 있다)', () => {
    const services = [testService({ service: 'api', lastRunSha: head })];
    expect(buildChecklistTestEvidence(services, head, 1)[0]!.matchesHead).toBe(false);
  });

  it('실행한 적이 없으면(lastRunSha 없음) matchesHead가 거짓이다', () => {
    const services = [testService({ service: 'api' })];
    expect(buildChecklistTestEvidence(services, head, 0)[0]!.matchesHead).toBe(false);
  });
});

describe('buildRequirementTestRunEvidence(요구사항별 테스트 탭 증거, 버그 리포트)', () => {
  const head = { sha: 'abc123', shortSha: 'abc123' };

  it('HEAD에서 돈 실행 중 이 요구사항 id가 붙어 통과한 행을 센다', () => {
    const services = [
      testService({
        service: 'api',
        lastRunSha: head.sha,
        lastRunAt: '2026-01-01T09:17:00.000Z',
        rows: [testRow({ requirementIds: ['R1'], status: 'pass' }), testRow({ requirementIds: ['R2'], status: 'pass' })],
      }),
    ];
    const evidence = buildRequirementTestRunEvidence(services, 'R1', head, 0);
    expect(evidence).toEqual({ at: '2026-01-01T09:17:00.000Z', sha: head.sha, shortSha: head.shortSha, passed: 1, failed: 0 });
  });

  it('실패한 행이 있으면 failed로 센다', () => {
    const services = [testService({ lastRunSha: head.sha, lastRunAt: '2026-01-01T00:00:00.000Z', rows: [testRow({ requirementIds: ['R1'], status: 'fail' })] })];
    expect(buildRequirementTestRunEvidence(services, 'R1', head, 0)).toMatchObject({ passed: 0, failed: 1 });
  });

  it('이 요구사항을 언급하는 행이 하나도 없으면 undefined를 돌려준다', () => {
    const services = [testService({ lastRunSha: head.sha, rows: [testRow({ requirementIds: ['R2'], status: 'pass' })] })];
    expect(buildRequirementTestRunEvidence(services, 'R1', head, 0)).toBeUndefined();
  });

  it('HEAD와 체크포인트가 다른 서비스의 결과는 세지 않는다', () => {
    const services = [testService({ lastRunSha: 'other-sha', rows: [testRow({ requirementIds: ['R1'], status: 'pass' })] })];
    expect(buildRequirementTestRunEvidence(services, 'R1', head, 0)).toBeUndefined();
  });

  it('체크포인트가 없는 세션(head undefined)이면 undefined를 돌려준다', () => {
    const services = [testService({ lastRunSha: head.sha, rows: [testRow({ requirementIds: ['R1'], status: 'pass' })] })];
    expect(buildRequirementTestRunEvidence(services, 'R1', undefined, 0)).toBeUndefined();
  });
});

describe('buildMatrixTestRunRows(실행 환경 조건부 표시를 reason으로 옮긴다, 다그푸딩 마찰 152)', () => {
  const head = { sha: 'abc123', shortSha: 'abc123' };

  it('status가 not-run인 행도 빠뜨리지 않고(실행 기록 없음을 가려야 하므로) envConditionalReasons를 reason으로 합친다', () => {
    const services = [
      testService({
        lastRunSha: head.sha,
        lastRunAt: '2026-01-01T09:17:00.000Z',
        rows: [
          testRow({
            requirementIds: ['R12'],
            status: 'not-run',
            displayName: 'R12: 방송 특가 한정 수량 동시 주문',
            envConditionalReasons: ['@Tag("integration")', '@Testcontainers'],
          }),
        ],
      }),
    ];
    const rows = buildMatrixTestRunRows(services, head, 0);
    expect(rows).toEqual([
      {
        id: 'R12',
        file: 'OrderTest.java',
        name: 'R12: 방송 특가 한정 수량 동시 주문',
        status: 'not-run',
        at: '2026-01-01T09:17:00.000Z',
        sha: head.sha,
        shortSha: head.shortSha,
        reason: '@Tag("integration")·@Testcontainers',
      },
    ]);
  });

  it('envConditionalReasons가 없으면 reason 필드 자체가 없다', () => {
    const services = [testService({ lastRunSha: head.sha, rows: [testRow({ requirementIds: ['R1'], status: 'pass' })] })];
    const rows = buildMatrixTestRunRows(services, head, 0);
    expect(rows[0]).not.toHaveProperty('reason');
  });

  it('HEAD와 체크포인트가 다른 서비스는 아예 들어오지 않는다(실행 자체가 없었다는 뜻이라 "실행 기록 없음"과 다르다)', () => {
    const services = [testService({ lastRunSha: 'other-sha', rows: [testRow({ requirementIds: ['R1'], status: 'not-run' })] })];
    expect(buildMatrixTestRunRows(services, head, 0)).toEqual([]);
  });
});

describe('gateReportNotFoundEntry(게이트 보고서 수거 실패를 보이게 한다, 다그푸딩 마찰 140)', () => {
  const now = '2026-01-01T00:00:00.000Z';

  it('이전 기록이 없으면(이 서비스를 처음 모아 봤다) 안내를 담은 항목을 돌려준다', () => {
    const entry = gateReportNotFoundEntry(undefined, 'vitest', 'sha1', now);
    expect(entry).toMatchObject({ at: now, source: 'gate', runner: 'vitest', run: { cases: [] }, sha: 'sha1' });
    expect(entry?.error).toContain('보고서를 찾지 못했습니다');
  });

  it('이전에 성공한 기록이 있으면 덮어쓰지 않는다(그 결과는 "이전 실행"으로 테스트 탭에 남는다)', () => {
    const previous: StoredTestRun = { at: '2025-12-31T00:00:00.000Z', source: 'gate', runner: 'vitest', run: { cases: [{ classOrFile: 'a', name: 'R1', result: { status: 'pass' } }] }, sha: 'old-sha' };
    expect(gateReportNotFoundEntry(previous, 'vitest', 'sha1', now)).toBeUndefined();
  });

  it('이전에도 이미 보고서를 못 찾았으면(계속 실패 중) 시각을 새로 고쳐 안내를 이어 돌려준다', () => {
    const previous: StoredTestRun = { at: '2025-12-31T00:00:00.000Z', source: 'gate', runner: 'vitest', run: { cases: [] }, sha: 'old-sha', error: '게이트가 돌린 테스트 명령의 보고서를 찾지 못했습니다(…)' };
    const entry = gateReportNotFoundEntry(previous, 'vitest', 'sha1', now);
    expect(entry).toMatchObject({ at: now, sha: 'sha1' });
    expect(entry?.error).toBeDefined();
  });
});
