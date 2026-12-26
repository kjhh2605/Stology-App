// ⌘⇧D와 ⇧⌘D, cmd + shift + d를 같은 단축키로 찾는다.
const KEY_WORDS = { cmd: '⌘', command: '⌘', shift: '⇧', opt: '⌥', option: '⌥', alt: '⌥', ctrl: '⌃', control: '⌃', enter: '↩', return: '↩' };
const MODS = '⌃⌥⇧⌘';
const squash = v => v.normalize('NFC').toLowerCase().replace(/[\s+]/g, '').replace(/[⌃⌥⇧⌘]{2,}/g,
  m => [...m].sort((a, b) => MODS.indexOf(a) - MODS.indexOf(b)).join(''));
export const normQuery = q => squash(q.toLowerCase().replace(/\b(cmd|command|shift|opt|option|alt|ctrl|control|enter|return)\b/g, m => KEY_WORDS[m]));

// 같은 사진 카드에서 검색 의도에 맞는 장면을 먼저 연다.
export function createSearch(items, dict) {
  const phone = dict.phoneTerms.map(squash);
  const fields = new Map();
  for (const it of items) {
    const [name, desc, where] = dict.items[it.id];
    const aliases = (dict.searchTerms[it.id] || []).map(squash);
    if (it.id === 'n-image') aliases.push(...phone);
    fields.set(it.id, {
      name: squash(name), keys: squash((it.keys || []).join('')), aliases,
      category: squash(dict.categories[it.cat]), detail: squash(desc + ' ' + where),
    });
  }
  return {
    rank(id, q) {
      const f = fields.get(id);
      if (f.name === q || f.keys === q) return 0;
      if (f.aliases.includes(q)) return 1;
      if (f.name.startsWith(q)) return 2;
      if (f.name.includes(q) || f.keys.includes(q)) return 3;
      if (f.category.includes(q)) return 4;
      if (f.detail.includes(q) || f.aliases.some(a => a.includes(q))) return 5;
      return -1;
    },
    wantsPhone(query) {
      const q = normQuery(query);
      return phone.some(term => q.includes(term));
    },
  };
}
