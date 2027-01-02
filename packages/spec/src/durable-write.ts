/**
 * 갑자기 꺼져도(정전, 커널 멈춤, 강제 재부팅) 저장 파일이 비거나 반쪽이 되지 않게 쓴다(ADR-388).
 * 옆의 임시 파일에 쓰기 → 그 내용을 디스크에 내리기(fsync) → 이름 바꾸기 차례다. fsync가 없으면 이름만 먼저 바뀌고 내용은 사라질 수 있다.
 * 꺼진 뒤에는 앞 내용이나 새 내용 가운데 하나가 온전히 남는다. 이름 바꾸기까지 내려갔는지는 확인하지 않으므로 마지막 저장은 앞 내용으로 돌아갈 수 있다.
 *
 * 사람이 만든 것과 다시 얻을 수 없는 기록은 이 함수로 쓴다. Rust 쪽은 `jangseung_session::store::write_file_atomic`이 같은 차례로 쓴다.
 * 이 함수를 거치지 않고 이름을 바꾸는 자리는 `durable-write-places.test.ts`에 까닭과 함께 적는다
 */
import { randomBytes } from 'node:crypto';
import { closeSync, fchmodSync, fsyncSync, openSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { open, rename, rm, type FileHandle } from 'node:fs/promises';

export interface DurableWriteOptions {
  /** 새 파일의 권한. 주면 umask와 상관없이 이 값이고, 없으면 umask를 따른다 */
  mode?: number;
}

/** fsync를 받지 않는 파일 시스템(일부 네트워크 폴더)의 답. 그런 곳에서는 저장을 막지 않고 fsync 없이 쓴다 */
const NO_SYNC = new Set(['EINVAL', 'ENOTSUP', 'EOPNOTSUPP', 'ENOSYS']);

function passNoSync(error: unknown): void {
  if (!NO_SYNC.has((error as NodeJS.ErrnoException).code ?? '')) throw error;
}

/** 추측할 수 없는 이름을 새로 만들기만 한다(`wx`). 이미 있는 파일이나 링크 위에 쓰지 않고, 동시에 쓰는 둘이 서로의 임시 파일을 건드리지 않는다 */
const tempFor = (file: string): string => `${file}.${process.pid}.${randomBytes(8).toString('hex')}.tmp`;

/** 연 파일의 내용을 디스크에 내린다. 이름 바꾸기를 직접 하는 자리가 그 앞에 부른다 */
export async function syncContent(handle: Pick<FileHandle, 'sync'>): Promise<void> {
  await handle.sync().catch(passNoSync);
}

/** 폴더는 부르는 쪽이 만든다. 실패하면 임시 파일을 지우고 던지며, 앞 파일은 그대로다 */
export function writeDurableSync(file: string, text: string, options: DurableWriteOptions = {}): void {
  const temp = tempFor(file);
  const fd = openSync(temp, 'wx', options.mode ?? 0o666);
  try {
    try {
      if (options.mode !== undefined) fchmodSync(fd, options.mode);
      writeFileSync(fd, text);
      try {
        fsyncSync(fd);
      } catch (error) {
        passNoSync(error);
      }
    } finally {
      closeSync(fd);
    }
    renameSync(temp, file);
  } catch (error) {
    rmSync(temp, { force: true });
    throw error;
  }
}

/** `writeDurableSync`와 같다. 서버처럼 기다리는 동안 다른 요청을 받아야 하는 곳에서 쓴다 */
export async function writeDurable(file: string, text: string, options: DurableWriteOptions = {}): Promise<void> {
  const temp = tempFor(file);
  const handle = await open(temp, 'wx', options.mode ?? 0o666);
  try {
    try {
      if (options.mode !== undefined) await handle.chmod(options.mode);
      await handle.writeFile(text);
      await syncContent(handle);
    } finally {
      await handle.close();
    }
    await rename(temp, file);
  } catch (error) {
    await rm(temp, { force: true });
    throw error;
  }
}

/** 읽지 못한 파일을 새로 쓰기 전에 `<파일>.broken`으로 옮기고 그 경로를 준다. 옮기지 못하면 던진다(그때는 덮어쓰지 않는다) */
export function setAsideBroken(file: string): string {
  const aside = `${file}.broken`;
  renameSync(file, aside);
  return aside;
}
