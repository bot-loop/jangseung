import { describe, expect, it } from 'vitest';
import { terminalPasteText } from '../terminal';
import { chooseTerminalAutoModel, isAutoModel, restoreAutoTier } from './terminal-auto-model';

/**
 * 모델 "자동" 세션의 터미널 CLI를 띄울 때 고르는 단계(#1842). 첫 요청 글과 캐시된 한도를 인자로 받아 순수하게 시험한다.
 * 진짜 사용량 API·진짜 claude를 부르지 않는다
 */
const NOW = Date.parse('2026-12-11T00:00:00Z');
const FIVE_HOUR_MS = 5 * 60 * 60_000;
const WEEK_MS = 7 * 24 * 60 * 60_000;

function quota(fiveUsed: number, fiveLeft: number, weekUsed: number, weekLeft: number) {
  return {
    fetchedAt: new Date(NOW - 60_000).toISOString(),
    windows: [
      { kind: 'five_hour', usedPercent: fiveUsed, resetsAt: new Date(NOW + fiveLeft * FIVE_HOUR_MS).toISOString() },
      { kind: 'weekly', usedPercent: weekUsed, resetsAt: new Date(NOW + weekLeft * WEEK_MS).toISOString() },
    ],
  };
}

const RISKY = terminalPasteText('결제 승인 로직을 고쳐줘');

describe('isAutoModel', () => {
  it('세션 모델 값 "auto"(앞뒤 빈칸·대소문자 무관)만 자동이다', () => {
    expect(isAutoModel('auto')).toBe(true);
    expect(isAutoModel(' Auto ')).toBe(true);
    expect(isAutoModel('opus')).toBe(false);
    expect(isAutoModel(undefined)).toBe(false);
    expect(isAutoModel('')).toBe(false);
  });
});

describe('chooseTerminalAutoModel', () => {
  it('여유가 넉넉하고 첫 요청이 위험한 만들기면 fable을 고르고 알림에 이유(창별 사용률·여유)를 적는다', () => {
    const choice = chooseTerminalAutoModel({ initialPrompt: RISKY, quota: quota(20, 0.5, 20, 0.5), nowMs: NOW });
    expect(choice.tier).toBe('fable');
    expect(choice.notice).toContain('Fable');
    expect(choice.notice).toContain('5시간 사용 20%·여유 +0.30');
    expect(choice.notice).toContain('주간 사용 20%·여유 +0.30');
    expect(choice.notice).not.toMatch(/ADR-\d/);
  });

  it('한도 압박이면 한 단계 내린다(opus → sonnet)', () => {
    expect(chooseTerminalAutoModel({ initialPrompt: RISKY, quota: quota(20, 0.5, 88, 0.5), nowMs: NOW }).tier).toBe('sonnet');
  });

  it('한도를 모르면 기본 규칙(위험한 만들기는 opus)이고 알림에 모른다고 적는다', () => {
    const choice = chooseTerminalAutoModel({ initialPrompt: RISKY, nowMs: NOW });
    expect(choice.tier).toBe('opus');
    expect(choice.notice).toContain('한도를 몰라');
  });

  it('첫 요청이 없으면 보통 만들기로 보고 sonnet, 한도 조정은 그대로 한다', () => {
    expect(chooseTerminalAutoModel({ nowMs: NOW }).tier).toBe('sonnet');
    expect(chooseTerminalAutoModel({ quota: quota(20, 0.5, 20, 0.5), nowMs: NOW }).tier).toBe('sonnet');
    expect(chooseTerminalAutoModel({ stickyTier: 'fable', quota: quota(90, 0.05, 20, 0.5), nowMs: NOW }).tier).toBe('opus');
  });

  it('읽기만 하는 첫 요청은 만들기 요청이 아니므로 첫 요청이 없는 것처럼 고른다(질문 글의 낱말로 CLI 전체의 단계를 정하지 않는다)', () => {
    const ask = terminalPasteText('결제 승인 로직이 어떻게 동작하는지 설명해줘', { readOnly: true });
    expect(chooseTerminalAutoModel({ initialPrompt: ask, nowMs: NOW }).tier).toBe('sonnet');
    expect(chooseTerminalAutoModel({ initialPrompt: terminalPasteText('결제 승인 로직이 어떻게 동작하는지 설명해줘'), nowMs: NOW }).tier).toBe('opus');
  });

  it('앞서 띄울 때 고른 단계를 stickiness로 쓴다: 압박이 아니면 내리지 않고, 압박이면 내린다', () => {
    expect(chooseTerminalAutoModel({ stickyTier: 'opus', quota: quota(50, 0.5, 50, 0.5), nowMs: NOW }).tier).toBe('opus');
    expect(chooseTerminalAutoModel({ stickyTier: 'opus', nowMs: NOW }).tier).toBe('opus');
    expect(chooseTerminalAutoModel({ stickyTier: 'opus', quota: quota(20, 0.5, 80, 0.5), nowMs: NOW }).tier).toBe('sonnet');
  });
});

describe('restoreAutoTier', () => {
  it('저장 파일의 값 가운데 네 단계 이름만 되살린다', () => {
    expect(restoreAutoTier('fable')).toBe('fable');
    expect(restoreAutoTier('opus')).toBe('opus');
    expect(restoreAutoTier('auto')).toBeUndefined();
    expect(restoreAutoTier(3)).toBeUndefined();
    expect(restoreAutoTier(undefined)).toBeUndefined();
  });
});
