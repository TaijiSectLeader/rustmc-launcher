/* MC Weather Launcher 界面多语言（跟随系统 / 设置切换）
 * 源码文案为简体中文；英文及其他语言由 i18n-data.js 提供翻译表。
 * 采用 DOM 文本/属性逐节点翻译：动态 innerHTML、弹窗、toast 都会被 MutationObserver 自动翻译。
 */
(() => {
  'use strict';

  const STORAGE_KEY = 'mcw.launcher.language';
  const SYSTEM_VALUE = 'system';

  // 与实例设置中的 Minecraft 游戏语言一一对应（16 种）。
  const LANGUAGES = [
    { code: 'zh-CN', label: '简体中文', htmlLang: 'zh-CN' },
    { code: 'zh-TW', label: '繁體中文', htmlLang: 'zh-TW' },
    { code: 'en-US', label: 'English (US)', htmlLang: 'en-US' },
    { code: 'ja-JP', label: '日本語', htmlLang: 'ja' },
    { code: 'ko-KR', label: '한국어', htmlLang: 'ko' },
    { code: 'ru-RU', label: 'Русский', htmlLang: 'ru' },
    { code: 'de-DE', label: 'Deutsch', htmlLang: 'de' },
    { code: 'fr-FR', label: 'Français', htmlLang: 'fr' },
    { code: 'es-ES', label: 'Español', htmlLang: 'es' },
    { code: 'pt-BR', label: 'Português (BR)', htmlLang: 'pt-BR' },
    { code: 'it-IT', label: 'Italiano', htmlLang: 'it' },
    { code: 'pl-PL', label: 'Polski', htmlLang: 'pl' },
    { code: 'tr-TR', label: 'Türkçe', htmlLang: 'tr' },
    { code: 'uk-UA', label: 'Українська', htmlLang: 'uk' },
    { code: 'vi-VN', label: 'Tiếng Việt', htmlLang: 'vi' },
    { code: 'th-TH', label: 'ไทย', htmlLang: 'th' },
  ];
  const BY_CODE = new Map(LANGUAGES.map((l) => [l.code, l]));
  const SOURCE_CODE = 'zh-CN';

  const SKIP_TAGS = new Set(['SCRIPT', 'STYLE', 'PRE', 'CODE', 'TEXTAREA', 'NOSCRIPT', 'KBD', 'SAMP']);
  const SKIP_SELECTOR = '[data-i18n-skip], .notranslate, .no-translate, .log-view';
  const TRANSLATE_ATTRS = ['placeholder', 'title', 'aria-label', 'alt'];

  const DATA = (window.MCW_I18N && typeof window.MCW_I18N === 'object') ? window.MCW_I18N : {};
  const RAW_LOCALES = (DATA.locales && typeof DATA.locales === 'object') ? DATA.locales : {};
  const RAW_PATTERNS = (DATA.patterns && typeof DATA.patterns === 'object') ? DATA.patterns : {};

  const hasHan = (s) => /[\u3400-\u9fff]/.test(String(s || ''));
  const collapse = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const escapeRegExp = (s) => String(s).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

  let setting = SYSTEM_VALUE;
  let systemLocale = '';
  let current = SOURCE_CODE;
  let dict = null;          // Object: 中文 key -> 翻译
  let patterns = [];        // [{ re, tpl }]
  let patternCache = new Map();
  let observer = null;
  let started = false;
  let applying = false;

  const textState = new WeakMap();       // Text -> { src, out }
  const attrState = new WeakMap();       // Element -> Map(attr -> { src, out })
  const trackedText = new Set();
  const trackedEls = new Set();

  function readSetting() {
    try {
      const saved = localStorage.getItem(STORAGE_KEY);
      if (saved === SYSTEM_VALUE || BY_CODE.has(saved)) return saved;
    } catch (_) { /* localStorage 不可用时仅跟随系统 */ }
    return SYSTEM_VALUE;
  }

  /** 把操作系统语言代码（如 zh-Hans-CN、zh_CN.UTF-8、en-GB）映射到内置语言。 */
  function matchLanguage(raw) {
    const s = String(raw || '').trim().replace(/_/g, '-').toLowerCase();
    if (!s) return null;
    if (s.startsWith('zh')) {
      if (/(tw|hk|mo|hant)/.test(s)) return 'zh-TW';
      return 'zh-CN';
    }
    if (s.startsWith('en')) return 'en-US';
    if (s.startsWith('ja')) return 'ja-JP';
    if (s.startsWith('ko')) return 'ko-KR';
    if (s.startsWith('ru')) return 'ru-RU';
    if (s.startsWith('de')) return 'de-DE';
    if (s.startsWith('fr')) return 'fr-FR';
    if (s.startsWith('es')) return 'es-ES';
    if (s.startsWith('pt')) return 'pt-BR';
    if (s.startsWith('it')) return 'it-IT';
    if (s.startsWith('pl')) return 'pl-PL';
    if (s.startsWith('tr')) return 'tr-TR';
    if (s.startsWith('uk')) return 'uk-UA';
    if (s.startsWith('vi')) return 'vi-VN';
    if (s.startsWith('th')) return 'th-TH';
    return null;
  }

  function resolveCode(settingValue) {
    if (settingValue !== SYSTEM_VALUE && BY_CODE.has(settingValue)) return settingValue;
    return matchLanguage(systemLocale) || matchLanguage(navigator.language) || 'en-US';
  }

  function loadLocaleData(code) {
    if (code === SOURCE_CODE) {
      dict = null;
      patterns = [];
      patternCache = new Map();
      return;
    }
    dict = RAW_LOCALES[code] || null;
    const list = Array.isArray(RAW_PATTERNS[code]) ? RAW_PATTERNS[code] : [];
    patterns = list.map((p) => {
      try {
        return { re: new RegExp(p[0]), tpl: p[1] };
      } catch (_) {
        return null;
      }
    }).filter(Boolean);
    patternCache = new Map();
  }

  function translateCore(key) {
    if (current === SOURCE_CODE) return key;
    if (dict && Object.prototype.hasOwnProperty.call(dict, key)) {
      const v = dict[key];
      if (typeof v === 'string' && v) return v;
    }
    let cached = patternCache.get(key);
    if (cached !== undefined) return cached;
    let result = key;
    for (const p of patterns) {
      const m = p.re.exec(key);
      if (!m) continue;
      let out = p.tpl;
      for (let i = 1; i < m.length; i++) {
        out = out.split(`#${i - 1}#`).join(m[i]);
      }
      result = out;
      break;
    }
    if (patternCache.size > 2000) patternCache.clear();
    patternCache.set(key, result);
    return result;
  }

  /** 翻译任意一段源码文案（供 JS 主动调用；DOM 节点会自动翻译，无需手动调用）。 */
  function t(source) {
    if (source == null) return '';
    const key = collapse(source);
    if (!key || current === SOURCE_CODE) return String(source);
    return translateCore(key);
  }

  function nearestSkipped(el, forAttr = false) {
    if (!el || el.nodeType !== 1) return false;
    let p = el;
    while (p) {
      if (p.matches && p.matches(SKIP_SELECTOR)) return true;
      if (SKIP_TAGS.has(p.tagName)) {
        // textarea 的内容（用户输入）不翻译，但它自己的 placeholder 需要翻译
        if (forAttr && p === el && p.tagName === 'TEXTAREA') {
          // 允许继续检查祖先
        } else {
          return true;
        }
      }
      p = p.parentElement;
    }
    return false;
  }

  function translateRaw(raw) {
    const s = String(raw || '');
    if (!hasHan(s)) return s;
    const lead = (s.match(/^\s*/) || [''])[0];
    const trail = (s.match(/\s*$/) || [''])[0];
    const end = s.length - trail.length;
    if (end <= lead.length) return s;
    const core = s.slice(lead.length, end);
    const key = collapse(core);
    const out = translateCore(key);
    if (!out || out === key) return s;
    return lead + out + trail;
  }

  function setNodeText(node, value) {
    if (node.nodeValue === value) return;
    applying = true;
    try { node.nodeValue = value; } finally { applying = false; }
  }

  function setNodeAttr(el, name, value) {
    if (el.getAttribute(name) === value) return;
    applying = true;
    try { el.setAttribute(name, value); } finally { applying = false; }
  }

  function processTextNode(node) {
    if (!node || node.nodeType !== 3) return;
    const parent = node.parentElement;
    if (parent && nearestSkipped(parent)) return;
    const raw = node.nodeValue || '';
    const st = textState.get(node);
    if (st && st.out === raw) return; // 已是当前翻译结果
    if (!hasHan(raw)) {
      if (st) textState.delete(node);
      return;
    }
    const out = translateRaw(raw);
    textState.set(node, { src: raw, out });
    trackedText.add(node);
    if (out !== raw) setNodeText(node, out);
  }

  function processAttr(el, name) {
    if (!el || el.nodeType !== 1) return;
    if (nearestSkipped(el, true)) return;
    const cur = el.getAttribute(name);
    if (cur == null || !hasHan(cur)) return;
    let map = attrState.get(el);
    if (map) {
      const st = map.get(name);
      if (st && st.out === cur) return;
    }
    const out = translateRaw(cur);
    if (!map) {
      map = new Map();
      attrState.set(el, map);
    }
    map.set(name, { src: cur, out });
    trackedEls.add(el);
    if (out !== cur) setNodeAttr(el, name, out);
  }

  function processAttrs(el) {
    for (const name of TRANSLATE_ATTRS) {
      if (el.hasAttribute && el.hasAttribute(name)) processAttr(el, name);
    }
  }

  function walkTree(node) {
    if (!node) return;
    if (node.nodeType === 3) { processTextNode(node); return; }
    if (node.nodeType !== 1 && node.nodeType !== 11) return;
    if (node.nodeType === 1) {
      if (nearestSkipped(node, true)) return;
      processAttrs(node);
      if (nearestSkipped(node, false)) return;
    }
    const children = node.childNodes;
    if (!children) return;
    for (let i = 0; i < children.length; i++) {
      walkTree(children[i]);
    }
  }

  function pruneTracked() {
    for (const n of trackedText) {
      if (!n.isConnected) trackedText.delete(n);
    }
    for (const el of trackedEls) {
      if (!el.isConnected) trackedEls.delete(el);
    }
  }

  /** 切换语言后，把所有已跟踪的文本/属性按保存的源文案重新翻译。 */
  function refresh() {
    applying = true;
    try {
      for (const node of Array.from(trackedText)) {
        if (!node.isConnected) { trackedText.delete(node); continue; }
        const st = textState.get(node);
        if (!st) continue;
        const cur = node.nodeValue || '';
        if (cur !== st.out && cur !== st.src) {
          // 应用在切换前刚刚改写过的文本：以当前值为新源再翻一次
          const out = translateRaw(cur);
          textState.set(node, { src: cur, out });
          if (out !== cur) node.nodeValue = out;
          continue;
        }
        const out = translateRaw(st.src);
        st.out = out;
        if (cur !== out) node.nodeValue = out;
      }
      for (const el of Array.from(trackedEls)) {
        if (!el.isConnected) { trackedEls.delete(el); continue; }
        const map = attrState.get(el);
        if (!map) continue;
        for (const [name, st] of map.entries()) {
          const cur = el.getAttribute(name);
          if (cur !== st.out && cur !== st.src) {
            const out = translateRaw(cur || '');
            st.src = cur || '';
            st.out = out;
            if (out !== cur) el.setAttribute(name, out);
            continue;
          }
          const out = translateRaw(st.src);
          st.out = out;
          if (cur !== out) el.setAttribute(name, out);
        }
      }
    } finally {
      applying = false;
    }
  }

  function startObserver() {
    if (observer || typeof MutationObserver === 'undefined') return;
    observer = new MutationObserver((mutations) => {
      if (applying) return;
      for (const m of mutations) {
        if (m.type === 'childList') {
          for (const n of m.addedNodes) walkTree(n);
        } else if (m.type === 'characterData') {
          processTextNode(m.target);
        } else if (m.type === 'attributes') {
          processAttr(m.target, m.attributeName);
        }
      }
      if (trackedText.size > 4000 || trackedEls.size > 2000) pruneTracked();
    });
    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: TRANSLATE_ATTRS,
    });
  }

  function applyLanguage(code) {
    const lang = BY_CODE.get(code) ? code : 'en-US';
    current = lang;
    loadLocaleData(lang);
    document.documentElement.lang = (BY_CODE.get(lang) || {}).htmlLang || lang;
    if (started) refresh();
  }

  function settingLabel() {
    const effective = resolveCode(setting);
    return (BY_CODE.get(effective) || BY_CODE.get('en-US')).label;
  }

  /** 启动时调用一次：systemLocale 来自后端 system_locale（拿不到时用 navigator.language）。 */
  function init(options = {}) {
    systemLocale = String(options.systemLocale || navigator.language || '');
    setting = readSetting();
    const code = resolveCode(setting);
    started = true;
    applyLanguage(code);
    walkTree(document.body);
    startObserver();
    return code;
  }

  function setSetting(value) {
    const next = (value === SYSTEM_VALUE || BY_CODE.has(value)) ? value : SYSTEM_VALUE;
    setting = next;
    try { localStorage.setItem(STORAGE_KEY, next); } catch (_) { /* 忽略存储异常 */ }
    const code = resolveCode(next);
    applyLanguage(code);
    return code;
  }

  function getLanguage() { return current; }
  function getSetting() { return setting; }
  function getSystemLocale() { return systemLocale; }
  function getEffectiveLabel() { return settingLabel(); }

  window.LauncherI18n = {
    LANGUAGES,
    SYSTEM_VALUE,
    init,
    t,
    refresh,
    setSetting,
    getSetting,
    getLanguage,
    getSystemLocale,
    getEffectiveLabel,
    matchLanguage,
    resolveCode,
  };
})();
