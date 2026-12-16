import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { CheckpointError, type CheckpointStore } from '@jangseung/agent';
import { Redactor, resolveSecrets } from '@jangseung/sandbox';
import { parseSpec, SPEC_FILE, type LoadedProject, type SecretSpec } from '@jangseung/spec';

/** Rust `spec_load`의 studio.yaml 상한과 같다(4MiB) */
const MAX_SPEC_BYTES = 4 * 1024 * 1024;

/**
 * 게이트 없이 남기는 체크포인트(다시 켜기의 문서 지키기·내 폴더 방식의 직접 수정)에 쓰는 시크릿 찾기(#1859).
 * `known`이 거짓이면 마지막 체크포인트가 선언한 시크릿을 끝까지 확인하지 못한 것이다: `find`는 부르면 던진다(찾지 못했다고 통과시키지 않는다)
 */
export interface ResumeSecretFinder {
  find: (text: string) => string[];
  /** 마지막 체크포인트의 선언을 끝까지 읽고 그 값을 모두 찾았는가 */
  known: boolean;
  /** 확인하지 못한 까닭(서버 로그용, 서버 경로가 들 수 있다). known이면 없다 */
  reason?: string;
}

/** 확인하지 못했을 때 `find`가 던지는 글. 서버 경로와 값을 싣지 않는다 */
export const CHECKPOINT_SECRETS_UNKNOWN = '마지막 체크포인트의 studio.yaml이 선언한 시크릿을 확인하지 못해 시크릿 검사 없이 체크포인트로 남기지 않았습니다(까닭은 서버 로그에 있습니다)';

type Declared = { ok: true; secrets: Array<[string, SecretSpec]> } | { ok: false; reason: string };

function declaredIn(source: string, where: string): Declared {
  try {
    return { ok: true, secrets: Object.entries(parseSpec(source).secrets ?? {}) };
  } catch (error) {
    return { ok: false, reason: `${where}의 ${SPEC_FILE}을 읽지 못했습니다: ${error instanceof Error ? error.message : String(error)}` };
  }
}

/** 체크포인트 저장소의 생성 파일 스냅샷(ADR-141)에서 studio.yaml을 읽는다. 없으면 undefined. 링크·일반 파일이 아닌 것·너무 큰 것은 읽지 않고 실패로 돌려준다(상한은 읽기 전에 본다) */
async function readSnapshotSpec(file: string): Promise<{ ok: true; text: string | undefined } | { ok: false; reason: string }> {
  let handle;
  try {
    handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'ENOENT' || code === 'ENOTDIR') return { ok: true, text: undefined };
    return { ok: false, reason: `생성 파일 스냅샷의 ${SPEC_FILE}을 열지 못했습니다(${code ?? String(error)}): ${file}` };
  }
  try {
    const info = await handle.stat();
    if (!info.isFile()) return { ok: false, reason: `생성 파일 스냅샷의 ${SPEC_FILE}이 일반 파일이 아닙니다: ${file}` };
    if (info.size > MAX_SPEC_BYTES) return { ok: false, reason: `생성 파일 스냅샷의 ${SPEC_FILE}이 너무 큽니다(${MAX_SPEC_BYTES}바이트까지): ${file}` };
    return { ok: true, text: await handle.readFile('utf8') };
  } catch (error) {
    return { ok: false, reason: `생성 파일 스냅샷의 ${SPEC_FILE}을 읽지 못했습니다(${(error as NodeJS.ErrnoException).code ?? String(error)}): ${file}` };
  } finally {
    await handle.close().catch(() => {});
  }
}

/**
 * 체크포인트(sha)의 studio.yaml이 선언한 시크릿. 커밋에 든 studio.yaml과 생성 파일 스냅샷(ADR-141, git 추적 밖의 studio.yaml) **둘 다** 읽어 합친다.
 * 이것은 **거부 목록**(찾아서 막는 쪽)의 입력이라 넓혀도 더 막을 뿐이다. 그래서 모르는 입력은 걸린 것으로 닫는다:
 *  - 있는데 읽지 못하거나(링크·서브모듈·일반 파일 아님·너무 큼·읽기 실패) 형식이 틀리면 확인하지 못한 것이다
 *  - 두 곳 모두 없으면 그 체크포인트는 시크릿을 선언하지 않았다(내 폴더 방식에서 studio.yaml을 git이 무시하면 체크포인트에 기록이 없다)
 */
async function checkpointDeclaredSecrets(checkpoints: CheckpointStore, sha: string): Promise<Declared> {
  const secrets = new Map<string, SecretSpec>();
  let committed;
  try {
    committed = await checkpoints.blobAt(SPEC_FILE, sha);
  } catch (error) {
    return { ok: false, reason: `체크포인트의 ${SPEC_FILE}을 꺼내지 못했습니다: ${error instanceof Error ? error.message : String(error)}` };
  }
  if (committed.kind === 'unsupported') return { ok: false, reason: `체크포인트의 ${SPEC_FILE}이 일반 파일이 아닙니다(${committed.mode})` };
  if (committed.kind === 'file') {
    if (committed.content.length > MAX_SPEC_BYTES) return { ok: false, reason: `체크포인트의 ${SPEC_FILE}이 너무 큽니다(${MAX_SPEC_BYTES}바이트까지)` };
    const declared = declaredIn(committed.content.toString('utf8'), '체크포인트');
    if (!declared.ok) return declared;
    for (const [name, spec] of declared.secrets) secrets.set(name, spec);
  }
  const snapshot = await readSnapshotSpec(checkpoints.excludedSnapshotFile(sha, SPEC_FILE));
  if (!snapshot.ok) return snapshot;
  if (snapshot.text !== undefined) {
    const declared = declaredIn(snapshot.text, '생성 파일 스냅샷');
    if (!declared.ok) return declared;
    for (const [name, spec] of declared.secrets) if (!secrets.has(name)) secrets.set(name, spec);
  }
  return { ok: true, secrets: [...secrets] };
}

/**
 * 다시 켜기에서 게이트 없이 남기는 체크포인트의 시크릿 찾기(#1859). 찾는 선언은 **버리기 전 작업 복사본의 선언 ∪ 마지막 체크포인트(sha)의 선언**이다.
 * 작업 복사본에서만 선언을 지워도 체크포인트가 선언한 시크릿의 값을 찾는다. 체크포인트에만 있는 이름의 값은 작업 복사본의 값과 같은 곳(서버 환경 변수·시크릿 파일)에서 찾는다.
 * 선언을 읽지 못했거나 체크포인트에만 있는 이름의 값을 찾지 못하면(값이 없으면 찾을 수 없다) `known: false`이고 `find`는 부르면 던진다:
 * 남길 파일이 없어 찾기를 부르지 않으면 아무것도 막지 않고, 남길 파일이 있으면 그 체크포인트를 만들지 않는다
 */
export async function resumeSecretFinder(
  checkpoints: CheckpointStore,
  sha: string,
  workingProject: LoadedProject,
  workingSecrets: Record<string, string>,
): Promise<ResumeSecretFinder> {
  const unknown = (reason: string): ResumeSecretFinder => ({
    known: false,
    reason,
    find: () => {
      throw new CheckpointError(CHECKPOINT_SECRETS_UNKNOWN);
    },
  });
  const declared = await checkpointDeclaredSecrets(checkpoints, sha);
  if (!declared.ok) return unknown(declared.reason);
  const extra = declared.secrets.filter(([name]) => !(name in workingSecrets));
  let extraValues: Record<string, string> = {};
  if (extra.length > 0) {
    try {
      extraValues = await resolveSecrets({ ...workingProject, secrets: extra });
    } catch (error) {
      // SecretError의 글에는 이름과 까닭만 있고 값은 없다
      return unknown(`마지막 체크포인트가 선언한 시크릿의 값을 찾지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  const redactor = new Redactor({ ...extraValues, ...workingSecrets });
  return { known: true, find: (text) => redactor.find(text) };
}
