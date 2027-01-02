import { mkdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';
import type { ModelObservation } from '@jangseung/agent';
import { readEnv } from '@jangseung/spec/env';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import { setAsideBroken, writeDurableSync } from '@jangseung/spec/durable-write';

const LIMIT = 5_000;

export function observations(): ModelObservation[] {
  return read().kept;
}

function read(): { kept: ModelObservation[]; broken?: true } {
  try {
    const parsed: unknown = JSON.parse(readFileSync(filePath(), 'utf8'));
    if (!Array.isArray(parsed)) return { kept: [], broken: true };
    return { kept: parsed.filter(valid).slice(-LIMIT) };
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return { kept: [] };
    console.error('[b-studio] 모델 실측 기록을 읽지 못했습니다', error);
    return { kept: [], broken: true };
  }
}

export function recordObservation(observation: ModelObservation): void {
  if (!valid(observation)) throw new Error('모델 실측값이 올바르지 않습니다');
  const file = filePath();
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  const { kept, broken } = read();
  if (broken) setAsideBroken(file);
  writeDurableSync(file, JSON.stringify([...kept, observation].slice(-LIMIT), null, 2), { mode: 0o600 });
}

function filePath(): string {
  return path.resolve(
    readEnv(process.env, 'JANGSEUNG_MODEL_OBSERVATIONS_FILE') ?? pickCachePath(homedir(), 'model-observations.json'),
  );
}

function valid(value: unknown): value is ModelObservation {
  if (!value || typeof value !== 'object') return false;
  const item = value as Partial<ModelObservation>;
  return (
    typeof item.modelId === 'string' &&
    typeof item.passed === 'boolean' &&
    typeof item.latencyMs === 'number' &&
    Number.isFinite(item.latencyMs) &&
    item.latencyMs >= 0 &&
    (item.costUsd === undefined || (typeof item.costUsd === 'number' && Number.isFinite(item.costUsd) && item.costUsd >= 0))
  );
}
