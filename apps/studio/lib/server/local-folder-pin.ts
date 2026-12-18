import { randomBytes } from 'node:crypto';
import { lstat, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';

/**
 * 내 폴더 세션이 만들 때 잰 사용자 폴더의 실제 경로를 세션 상태 폴더의 체크포인트 저장소(`.git/`) 안 작은 파일에 남긴다(#1885). Rust 엔진도 같은 파일·같은 형식으로 쓰고 읽는다(`crates/jangseung-server/src/engine/local_folder_pin.rs`, #1903): 읽기 규칙을 바꾸면 양쪽을 함께 바꾼다. 스냅샷 스키마는 바꾸지 않고, 상태 폴더 바깥 목록에 새 파일이 보이지 않아 Rust 기준 사진도 그대로다.
 * 이어서 작업할 때 서버가 꺼진 사이 폴더 자리가 링크로 바뀌었어도, 지금 다시 재지 않고 이 값을 기억으로 쓴다.
 * 읽기는 **막는 쪽**이다: 모르면 `null`(지우는 효과 모두 거절).
 */
export const PINNED_FOLDER_FILE = path.join('.git', 'jangseung-local-folder-real');

export async function measureRealFolder(workDir: string): Promise<string | null> {
  return realpath(workDir).then((real) => (path.isAbsolute(real) ? real : null), () => null);
}

/** 임시 파일에 쓴 뒤 rename한다(0600). 쓰지 못하면 던진다 */
export async function writePinnedFolder(stateDir: string, real: string): Promise<void> {
  const target = path.join(stateDir, PINNED_FOLDER_FILE);
  const temp = `${target}.${randomBytes(6).toString('hex')}.tmp`;
  try {
    await writeFile(temp, real, { mode: 0o600, flag: 'wx' });
    await rename(temp, target);
  } catch (error) {
    await rm(temp, { force: true }).catch(() => {});
    throw error;
  }
}

/**
 * 이어서 작업할 때 쓸 기억. 파일이 있으면 그 값(빈 값·상대 경로·읽기 오류는 `null`). 파일이 없는 옛 세션은 그 시점 자리가
 * 링크가 아닌 진짜 폴더일 때만 지금 실제 경로, 아니면(링크·파일·없음·읽기 실패) `null`이다
 */
export async function readPinnedFolder(stateDir: string, workDir: string): Promise<string | null> {
  let text: string;
  try {
    text = await readFile(path.join(stateDir, PINNED_FOLDER_FILE), 'utf8');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') return null;
    const info = await lstat(workDir).catch(() => undefined);
    if (!info || info.isSymbolicLink() || !info.isDirectory()) return null;
    return measureRealFolder(workDir);
  }
  return text !== '' && path.isAbsolute(text) && !text.includes('\n') && !text.includes('\0') ? text : null;
}
