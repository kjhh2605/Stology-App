// capture.js 출력에서 카드 이미지를 꺼내 1200×630 JPEG(품질 92)로 public/og-ko.jpg·og-en.jpg에 저장한다. macOS sips를 쓴다.
// 실행: node landing/scripts/og/save.mjs /tmp/og.txt
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const input = process.argv[2];
if (!input) { console.error('사용법: node landing/scripts/og/save.mjs <capture.js 출력 파일>'); process.exit(1); }
const pub = resolve(dirname(fileURLToPath(import.meta.url)), '../../public');
const tmp = mkdtempSync(join(tmpdir(), 'stology-og-'));
let saved = 0;
for (const line of readFileSync(input, 'utf8').split('\n')) {
  const m = line.match(/^@@IMG (og-(?:ko|en)\.jpg) ([A-Za-z0-9+/=]+)\s*$/);
  if (!m) continue;
  const raw = join(tmp, m[1]);
  writeFileSync(raw, Buffer.from(m[2], 'base64'));
  execFileSync('sips', ['-s', 'format', 'jpeg', '-s', 'formatOptions', '92', '-z', '630', '1200', raw, '--out', join(pub, m[1])], { stdio: 'ignore' });
  console.log('저장:', join(pub, m[1]));
  saved++;
}
rmSync(tmp, { recursive: true, force: true });
if (saved !== 2) { console.error(`카드 2장 중 ${saved}장만 찾았습니다.`); process.exit(1); }
