// page.js·scenes.js 등 Aside 출력에서 "@@IMG <이름> <base64>" 줄을 꺼내 파일로 저장한다.
// 실행: node landing/qa/save-shots.mjs <출력 파일> [저장 폴더]   (저장 폴더 기본값: 임시 폴더의 stology-landing-qa)
// 화면 캡처는 저장소에 넣지 않는다.
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { join, basename } from 'node:path';
import { tmpdir } from 'node:os';

const [input, outdir = join(tmpdir(), 'stology-landing-qa')] = process.argv.slice(2);
if (!input) { console.error('사용법: node landing/qa/save-shots.mjs <출력 파일> [저장 폴더]'); process.exit(1); }
mkdirSync(outdir, { recursive: true });
let n = 0;
for (const line of readFileSync(input, 'utf8').split('\n')) {
  const m = line.match(/^@@IMG (\S+) ([A-Za-z0-9+/=]+)\s*$/);
  if (!m) continue;
  writeFileSync(join(outdir, basename(m[1])), Buffer.from(m[2], 'base64'));
  n++;
}
console.log(`${n}장 저장: ${outdir}`);
