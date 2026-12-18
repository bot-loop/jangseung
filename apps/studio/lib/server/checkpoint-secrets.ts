import { constants } from 'node:fs';
import { lstat, open, realpath, stat } from 'node:fs/promises';
import path from 'node:path';
import { CheckpointError, type CheckpointStore, type SecretFinder } from '@jangseung/agent';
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

/** 세션 중의 찾기(#1862)가 확인하지 못했을 때 `find`가 던지는 글. 서버 경로와 값을 싣지 않는다 */
export const SESSION_SECRETS_UNKNOWN = '작업 복사본이나 마지막 체크포인트의 studio.yaml이 선언한 시크릿을 확인하지 못해 시크릿 검사 없이 체크포인트로 남기지 않았습니다(까닭은 서버 로그에 있습니다)';

/** 게이트의 누출 검사(#1879)가 같은 까닭으로 바뀐 파일을 확인하지 못했을 때 던지는 글. 서버 경로와 값을 싣지 않는다 */
export const GATE_SECRETS_UNKNOWN = '작업 복사본이나 마지막 체크포인트의 studio.yaml이 선언한 시크릿을 확인하지 못해 바뀐 파일의 시크릿 검사를 끝내지 못했습니다(까닭은 서버 로그에 있습니다)';

/** 세션 중에 선언된 시크릿을 확인하지 못해 출력에서 다 가리지 못할 수 있을 때 세션에 한 번 남기는 알림(#1879). 서버 경로·이름·값을 싣지 않는다 */
export const SECRETS_UNREDACTED_NOTICE =
  'studio.yaml이 선언한 시크릿 중 확인하지 못한 것이 있어, 그 값은 화면·기록에서 가려지지 않을 수 있습니다. 확인할 때까지 바뀐 파일은 검증을 통과하지 못하고 체크포인트로 남지 않습니다(까닭은 서버 로그에 있습니다)';

type Declared = { ok: true; secrets: Array<[string, SecretSpec]> } | { ok: false; reason: string };

function declaredIn(source: string, where: string): Declared {
  try {
    return { ok: true, secrets: Object.entries(parseSpec(source).secrets ?? {}) };
  } catch (error) {
    return { ok: false, reason: `${where}의 ${SPEC_FILE}을 읽지 못했습니다: ${error instanceof Error ? error.message : String(error)}` };
  }
}

/** studio.yaml 파일을 읽는다(`where`는 글에 쓰는 자리 이름, `sameAs`를 주면 연 파일이 지금 그 경로가 가리키는 파일과 같아야 한다). 없으면 undefined. 링크·일반 파일이 아닌 것·너무 큰 것은 읽지 않고 실패로 돌려준다(상한은 읽기 전에 본다) */
async function readSpecFile(file: string, where: string, sameAs?: string): Promise<{ ok: true; text: string | undefined } | { ok: false; reason: string }> {
  let handle;
  try {
    // O_NONBLOCK: 일반 파일이 아닌 것(FIFO 등)을 열다 멈추지 않는다(Rust `read_project_text`와 같다). 일반 파일인지는 연 뒤에 본다
    handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    // 있는 것을 확인한 뒤(`sameAs`)에 사라졌으면 없는 파일이 아니라 모르는 입력이다
    if ((code === 'ENOENT' || code === 'ENOTDIR') && sameAs === undefined) return { ok: true, text: undefined };
    return { ok: false, reason: `${where}의 ${SPEC_FILE}을 열지 못했습니다(${code ?? String(error)}): ${file}` };
  }
  try {
    const info = await handle.stat();
    if (!info.isFile()) return { ok: false, reason: `${where}의 ${SPEC_FILE}이 일반 파일이 아닙니다: ${file}` };
    if (sameAs !== undefined) {
      const now = await stat(sameAs);
      if (now.dev !== info.dev || now.ino !== info.ino) return { ok: false, reason: `${where}의 ${SPEC_FILE}이 확인하는 동안 바뀌었습니다: ${sameAs}` };
    }
    if (info.size > MAX_SPEC_BYTES) return { ok: false, reason: `${where}의 ${SPEC_FILE}이 너무 큽니다(${MAX_SPEC_BYTES}바이트까지): ${file}` };
    // 확인한 크기 + 1바이트까지만 읽는다. 확인한 뒤에 자랐으면 끝까지 읽었는지 모르니 실패다
    const buffer = Buffer.alloc(info.size + 1);
    let length = 0;
    for (;;) {
      const { bytesRead } = await handle.read(buffer, length, buffer.length - length, length);
      if (bytesRead === 0 || (length += bytesRead) === buffer.length) break;
    }
    if (length > info.size) return { ok: false, reason: `${where}의 ${SPEC_FILE}이 읽는 동안 바뀌었습니다: ${file}` };
    return { ok: true, text: buffer.subarray(0, length).toString('utf8') };
  } catch (error) {
    return { ok: false, reason: `${where}의 ${SPEC_FILE}을 읽지 못했습니다(${(error as NodeJS.ErrnoException).code ?? String(error)}): ${file}` };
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
  const snapshot = await readSpecFile(checkpoints.excludedSnapshotFile(sha, SPEC_FILE), '생성 파일 스냅샷');
  if (!snapshot.ok) return snapshot;
  if (snapshot.text !== undefined) {
    const declared = declaredIn(snapshot.text, '생성 파일 스냅샷');
    if (!declared.ok) return declared;
    for (const [name, spec] of declared.secrets) if (!secrets.has(name)) secrets.set(name, spec);
  }
  return { ok: true, secrets: [...secrets] };
}

/**
 * 작업 복사본 studio.yaml의 지문(#1879). 링크 자신과 가리키는 곳을 함께 보고, 장치·inode·크기·수정·변경 시각(나노초)을 담는다.
 * 선언을 바꿨다 되돌려도 변경 시각이 남아 달라진다. 읽지 못하면 그 까닭이 지문이다(던지지 않는다). 없는 파일은 `x:ENOENT`다
 */
export async function secretSpecStamp(root: string): Promise<string> {
  const file = path.join(root, SPEC_FILE);
  const describeInfo = (info: { dev: bigint; ino: bigint; size: bigint; mtimeNs: bigint; ctimeNs: bigint }) => `${info.dev}:${info.ino}:${info.size}:${info.mtimeNs}:${info.ctimeNs}`;
  const failed = (error: unknown) => `x:${(error as NodeJS.ErrnoException).code ?? String(error)}`;
  const [link, target] = await Promise.all([lstat(file, { bigint: true }).then(describeInfo, failed), stat(file, { bigint: true }).then(describeInfo, failed)]);
  return `${link}|${target}`;
}

/** 지문에 "없음" 말고 읽지 못한 까닭(`x:EACCES` 등)이 들어 있는가. 읽지 못한 지문은 같아도 그대로라고 믿지 않는다 */
export function stampUnreadable(stamp: string): boolean {
  return stamp.split('|').some((part) => part.startsWith('x:') && part !== 'x:ENOENT');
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
  /** 작업 복사본 studio.yaml의 지문. `workingProject`를 읽기 **전에** 잡은 것이다(#1907). 커밋 직전에 `basisUnchanged`가 다시 본다 */
  workingSpecStamp: string,
): Promise<ResumeSecretFinder & { find: SecretFinder }> {
  const unknown = (reason: string): ResumeSecretFinder & { find: SecretFinder } => {
    const find: SecretFinder = () => {
      throw new CheckpointError(CHECKPOINT_SECRETS_UNKNOWN);
    };
    return { known: false, reason, find };
  };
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
  const find: SecretFinder = (text) => redactor.find(text);
  // 찾기를 만든 근거(선언을 읽기 전에 잡은 지문)를 찾기와 묶는다(#1907, ADR-358): 지문이 달라졌거나 읽지 못하면 커밋하지 않는다(모르는 입력은 닫는다)
  find.basisUnchanged = async () => {
    if (stampUnreadable(workingSpecStamp)) return false;
    const now = await secretSpecStamp(workingProject.root);
    return now === workingSpecStamp && !stampUnreadable(now);
  };
  return { known: true, find };
}

/**
 * 작업 복사본의 studio.yaml(`projectRoot` 바로 아래)을 읽는다. 없으면 undefined. `loadProject`(Rust `read_project_text`)와 같은 규칙으로 읽는다:
 * 프로젝트 안을 가리키는 링크는 따라가고, 밖을 가리키는 링크는 읽지 않는다(실패). 연 뒤에는 링크를 따라가지 않고(O_NOFOLLOW) 일반 파일인지·상한 안인지 읽기 전에 본다
 */
async function readWorkingSpec(projectRoot: string): Promise<{ ok: true; text: string | undefined } | { ok: false; reason: string }> {
  const file = path.join(projectRoot, SPEC_FILE);
  const failed = (what: string, error: unknown) => ({ ok: false as const, reason: `작업 복사본의 ${SPEC_FILE}을 ${what}(${(error as NodeJS.ErrnoException).code ?? String(error)}): ${file}` });
  let realRoot: string;
  try {
    realRoot = await realpath(projectRoot);
  } catch (error) {
    return failed('읽을 프로젝트 폴더를 확인하지 못했습니다', error);
  }
  // 없는 파일만 "선언이 없다"다. 가리키는 곳이 없는 링크는 없는 파일이 아니다(모르는 입력)
  try {
    await lstat(file);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'ENOENT') return { ok: true, text: undefined };
    return failed('확인하지 못했습니다', error);
  }
  let realFile: string;
  try {
    realFile = await realpath(file);
  } catch (error) {
    return failed('따라가지 못했습니다', error);
  }
  const relative = path.relative(realRoot, realFile);
  if (relative === '' || relative === '..' || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) {
    return { ok: false, reason: `작업 복사본의 ${SPEC_FILE}이 프로젝트 폴더 밖을 가리킵니다: ${file}` };
  }
  // 확인과 여는 것 사이에 경로가 다른 곳을 가리키게 바뀌었을 수 있다: 연 파일이 지금 그 경로가 가리키는 파일과 같은지 본다(Rust `read_project_text`와 같다)
  return readSpecFile(realFile, '작업 복사본', file);
}

/** 세션이 이미 쥔 시크릿(샌드박스를 만들 때 넘긴 값). 이 이름은 다시 구하지 않고 `find`로 찾는다 */
export interface HeldSecrets {
  names: readonly string[];
  find: (text: string) => string[];
}

/** 세션 중의 시크릿 찾기(#1862)와, 그 시점의 선언 중 세션이 쥐지 않은 이름의 값(#1879) */
export interface SessionSecretFinder extends ResumeSecretFinder {
  /**
   * 쥐지 않은 이름 중 값을 구한 것(이름 → 값). 출력 가림에 더한다(`Sandbox.addSecrets`). `known`이 거짓이어도 구한 만큼은 든다:
   * 선언 하나를 읽지 못해도 나머지 선언에서 구한 값은 가린다
   */
  added: Record<string, string>;
  /**
   * 확인하지 못한 까닭이 **작업 복사본 studio.yaml의 형식 오류 하나뿐**인가(파일은 끝까지 읽었고, 다른 선언은 모두 읽고 그 값도 모두 구했다).
   * 이때 게이트는 같은 파일을 다시 읽다 선언 오류로 돌려보내므로, 누출 검사는 `known`(구한 값)으로 찾고 판정은 게이트의 선언 오류에 맡긴다(#1879).
   * 체크포인트의 찾기는 이 값과 상관없이 던진다(두 번째 겹)
   */
  onlyWorkingSpecInvalid: boolean;
  /** 구한 값(쥔 값 ∪ `added`)으로 찾는다. `known`이 거짓이어도 던지지 않는다 */
  findKnown: (text: string) => string[];
  /**
   * 찾기를 만들 때 **선언을 읽기 전에** 잡은 작업 복사본 studio.yaml의 지문(#1879 ③). 호출한 쪽이 채운다(`refreshSessionSecrets`).
   * 커밋 직전에 같은 지문인지 다시 보려고 찾기와 함께 둔다
   */
  specStamp?: string;
}

/**
 * 세션 중에 남기는 체크포인트(게이트 체크포인트·문서 체크포인트·되돌리기의 문서 지키기·내 폴더 방식의 직접 수정)의 시크릿 찾기(#1862).
 * 게이트의 시크릿 누출 검사와 출력 가림도 같은 선언으로 찾고 가린다(#1879).
 * 찾는 선언은 **그 시점의 선언**이다: 세션이 쥔 시크릿(샌드박스를 만들 때의 선언) ∪ 작업 복사본의 지금 studio.yaml ∪ 마지막 체크포인트의 선언(커밋 판과 생성 파일 스냅샷).
 * 마지막 체크포인트는 세션이 기억한 것(`remembered`)과 지금 git HEAD **둘 다**다(커밋은 HEAD 위에 놓인다. 둘이 다르면 둘 다 읽는다).
 * 거부 목록(찾아서 막는 쪽)이라 넓혀도 더 막을 뿐이다. 쥐지 않은 이름의 값은 만들 때와 같은 곳(서버 환경 변수·시크릿 파일)에서 지금 다시 구한다.
 * 선언을 읽지 못했거나 쥐지 않은 이름의 값을 구하지 못하면 `known: false`이고 `find`는 부르면 던진다(#1859와 같은 규칙):
 * 남길 파일이 없어 찾기를 부르지 않으면 아무것도 막지 않고, 남길 파일이 있으면 그 체크포인트를 만들지 않는다.
 * 한 곳에서 실패해도 나머지 곳은 끝까지 읽고 구할 수 있는 값은 모두 구한다(`added`, 가림에 쓴다). 이 함수 자신은 던지지 않는다
 */
export async function sessionSecretFinder(
  checkpoints: CheckpointStore,
  remembered: string | undefined,
  project: LoadedProject,
  held: HeldSecrets,
): Promise<SessionSecretFinder> {
  const secrets = new Map<string, SecretSpec>();
  let failure: string | undefined;
  let failures = 0;
  let workingSpecInvalid = false;
  const fail = (reason: string) => {
    failure ??= reason;
    failures += 1;
  };
  const add = (declared: Declared) => {
    if (!declared.ok) return fail(declared.reason);
    for (const [name, spec] of declared.secrets) if (!secrets.has(name)) secrets.set(name, spec);
  };
  try {
    const working = await readWorkingSpec(project.root);
    if (!working.ok) fail(working.reason);
    else if (working.text !== undefined) {
      const declared = declaredIn(working.text, '작업 복사본');
      if (!declared.ok) workingSpecInvalid = true;
      add(declared);
    }
  } catch (error) {
    // 예상하지 못한 실패도 확인하지 못한 것이다(통과시키지 않는다)
    fail(`시크릿 선언을 확인하다 실패했습니다: ${error instanceof Error ? error.message : String(error)}`);
  }
  try {
    const head = (await checkpoints.list(1))[0]?.sha;
    for (const sha of new Set([remembered, head].filter((sha): sha is string => sha !== undefined))) add(await checkpointDeclaredSecrets(checkpoints, sha));
  } catch (error) {
    fail(`시크릿 선언을 확인하다 실패했습니다: ${error instanceof Error ? error.message : String(error)}`);
  }
  const heldNames = new Set(held.names);
  const extra = [...secrets].filter(([name]) => !heldNames.has(name));
  let added: Record<string, string> = {};
  if (extra.length > 0) {
    try {
      added = await resolveSecrets({ ...project, secrets: extra });
    } catch (error) {
      // SecretError의 글에는 이름과 까닭만 있고 값은 없다
      fail(`세션을 만든 뒤 선언된 시크릿의 값을 구하지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
      // 가림에 쓸 값은 이름마다 따로 구한다(값이 없는 이름 하나 때문에 구할 수 있는 값까지 가리지 못하지 않게)
      for (const entry of extra) {
        const one = await resolveSecrets({ ...project, secrets: [entry] }).catch(() => ({}) as Record<string, string>);
        added = { ...added, ...one };
      }
    }
  }
  const extraRedactor = Object.keys(added).length > 0 ? new Redactor(added) : undefined;
  const findKnown = extraRedactor ? (text: string) => [...new Set([...held.find(text), ...extraRedactor.find(text)])] : held.find;
  if (failure !== undefined) {
    return {
      known: false,
      reason: failure,
      added,
      onlyWorkingSpecInvalid: workingSpecInvalid && failures === 1,
      findKnown,
      find: () => {
        throw new CheckpointError(SESSION_SECRETS_UNKNOWN);
      },
    };
  }
  return { known: true, added, onlyWorkingSpecInvalid: false, findKnown, find: findKnown };
}
