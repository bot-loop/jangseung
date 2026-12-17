import { chmod, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { LoadedProject } from '@jangseung/spec';
import { afterEach, describe, expect, it } from 'vitest';
import { Redactor } from '../secrets';
import { LocalDockerProvider } from './compose-provider';

/**
 * 이슈 #1879: 샌드박스의 가림(`redact`, `exec()` 출력)과 찾기(`findSecrets`)는 만들 때 받은 시크릿 값만 알았다.
 * 세션 중에 studio.yaml에 새로 선언한 시크릿의 값은 세션이 구해 `addSecrets`로 더한다. 가짜 docker(명령 출력에 값을 그대로 찍는다)와 지어낸 값만 쓴다
 */
const HELD = 'pk_test_fake_1879_held_aaaa';
const ADDED = 'pk_test_fake_1879_added_bbbb';
const ADDED_AGAIN = 'pk_test_fake_1879_added_cccc';

describe('세션 중에 더한 시크릿 값도 샌드박스가 가리고 찾는다(#1879)', { timeout: 20_000 }, () => {
  const dirs: string[] = [];
  afterEach(async () => {
    await Promise.all(dirs.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
  });

  const project = { spec: { name: 'shop' }, root: '/tmp/shop', composePath: '/tmp/shop/compose.yaml', managed: [], composeServices: ['api'], sharedVolumes: [], external: [], publicUrlRefs: [] } as unknown as LoadedProject;

  /** exec(`compose ... exec`)에 세 값을 모두 찍는 가짜 docker */
  async function fakeDocker(): Promise<string> {
    const dir = await mkdtemp(path.join(tmpdir(), 'add-secrets-'));
    dirs.push(dir);
    const bin = path.join(dir, 'docker');
    await writeFile(
      bin,
      `#!/bin/sh
for a in "$@"; do
  case "$a" in
    exec) printf 'held=%s added=%s again=%s\\n' '${HELD}' '${ADDED}' '${ADDED_AGAIN}'; exit 0 ;;
    config) echo '{"services":{}}'; exit 0 ;;
    ps) echo '[]'; exit 0 ;;
  esac
done
exit 0
`,
    );
    await chmod(bin, 0o755);
    return bin;
  }

  it('더한 값은 그 뒤의 exec 출력·redact에서 가리고 findSecrets가 찾는다. 만들 때 받은 값은 그대로 가린다', async () => {
    const sandbox = await new LocalDockerProvider({ dockerBin: await fakeDocker() }).create(project, { secrets: { HELD_KEY: HELD } });
    const before = await sandbox.exec('api', ['env']);
    expect(before.stdout).not.toContain(HELD);
    // 더하기 전: 세션 중에 선언한 값은 모른다
    expect(before.stdout).toContain(ADDED);
    expect(sandbox.findSecrets(`x ${ADDED}`)).toEqual([]);

    sandbox.addSecrets!({ PAYMENT_KEY: ADDED });
    const after = await sandbox.exec('api', ['env']);
    expect(after.stdout).not.toContain(HELD);
    expect(after.stdout).not.toContain(ADDED);
    expect(sandbox.redact(`token ${ADDED}`)).not.toContain(ADDED);
    expect(sandbox.findSecrets(`x ${ADDED} ${HELD}`).sort()).toEqual(['HELD_KEY', 'PAYMENT_KEY']);

    // 같은 이름의 다른 값을 더해도 앞 값은 빼지 않는다(넓히기만 한다). 찾은 이름은 한 번만 돌려준다
    sandbox.addSecrets!({ PAYMENT_KEY: ADDED_AGAIN });
    const again = await sandbox.exec('api', ['env']);
    expect(again.stdout).not.toContain(ADDED);
    expect(again.stdout).not.toContain(ADDED_AGAIN);
    expect(sandbox.findSecrets(`${ADDED} ${ADDED_AGAIN}`)).toEqual(['PAYMENT_KEY']);
    // 가리지 않은 출력(raw)은 그대로다(내부에서만 쓴다)
    expect((await sandbox.exec('api', ['env'], { raw: true })).stdout).toContain(ADDED);
  });

  it('Redactor는 같은 이름에 값이 여럿인 목록도 받는다', () => {
    const redactor = new Redactor([
      ['PAYMENT_KEY', ADDED],
      ['PAYMENT_KEY', ADDED_AGAIN],
    ]);
    expect(redactor.redact(`${ADDED} ${ADDED_AGAIN}`)).not.toMatch(/pk_test_fake/);
    expect(redactor.find(`${ADDED} ${ADDED_AGAIN}`)).toEqual(['PAYMENT_KEY']);
  });
});
