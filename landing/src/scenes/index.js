// 장면 목록. 첫 화면 투어, 핵심 기능 탭, 모든 기능 미리보기가 같은 장면을 쓴다.
// 지도와 사진 장면은 재생할 때만 받는다.
import { noteScenes } from './note-scenes.js';
import { pdfScenes } from './pdf-scenes.js';
import { aiScenes } from './ai-scenes.js';
import { interviewScenes } from './interview-scenes.js';

export const SCENES = { ...noteScenes, ...pdfScenes, ...aiScenes, ...interviewScenes };
export const LAZY_SCENES = {
  atlas: () => import('./atlas-loop.js').then(m => m.atlasLoop),
  'note-image': () => import('./photo-scenes.js').then(m => m.noteImage),
  'note-phone': () => import('./photo-scenes.js').then(m => m.notePhone),
};
export const hasScene = id => id in SCENES || id in LAZY_SCENES;

/** 장면 함수를 돌려준다(지식지도는 받아 온 뒤) */
export function loadScene(id) {
  if (SCENES[id]) return Promise.resolve(SCENES[id]);
  if (LAZY_SCENES[id]) return LAZY_SCENES[id]();
  return Promise.reject(new Error(`unknown scene: ${id}`));
}
