/* MC 天气启动器 —— 前端逻辑（全新重写） */

const tauriCore = (window.__TAURI__ && window.__TAURI__.core) || window.__TAURI__ || {};
const { invoke } = tauriCore;

/* ---------------- 全局状态 ---------------- */
const state = {
  view: 'play',
  accounts: [],
  localVersions: [],
  selectedInstance: null,
  config: null,
  tasks: [],
  // 下载页
  dlCategory: 'game',
  dlSource: 'modrinth',
  entries: [],
  loading: false,
  loader: { mcVersion: '', versions: [], selected: '' },
  activeTask: null,
  // 掏挖联机
  lan: {
    runtime: null,
    snap: null,
    busy: false,
    starting: false,
    polling: false,
    failures: 0,
    error: '',
    lastRole: '',
  },
};

/* ---------------- 账号头像 ---------------- */
// 后端返回 data URL，按账号 id 缓存在内存里，避免每次重绘都读盘/联网。
const avatarCache = new Map();

function avatarHtml(acc, cls = '') {
  const id = acc && acc.id ? esc(acc.id) : '';
  return `<span class="avatar ${cls}" ${id ? `data-acc="${id}"` : ''}>
    <i class="av-face"></i><i class="av-hat"></i>
  </span>`;
}

function applyAvatarSkin(el, url) {
  if (!el || !url) return;
  el.style.setProperty('--skin', `url("${url}")`);
}

async function hydrateAvatars(root = document) {
  const nodes = Array.from(root.querySelectorAll('.avatar[data-acc]'));
  await Promise.all(nodes.map(async (el) => {
    const id = el.dataset.acc;
    if (!id) return;
    if (avatarCache.has(id)) {
      const cached = avatarCache.get(id);
      if (cached) applyAvatarSkin(el, cached);
      return;
    }
    try {
      // 这里直接 invoke：头像失败是正常回退（离线账号/无皮肤），不弹 toast。
      const url = await invoke('get_account_avatar', { accountId: id });
      avatarCache.set(id, url);
      applyAvatarSkin(el, url);
    } catch (_) {
      // 缓存 null，避免每次重绘都重复请求；保持 CSS 内置的 Steve。
      avatarCache.set(id, null);
    }
  }));
}

/* ---------------- 工具 ---------------- */
function $(sel) { return document.querySelector(sel); }

// 转义外部/用户文本，避免拼进 innerHTML 时破坏 DOM 或注入。
function esc(s) {
  return String(s == null ? '' : s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function toast(msg, duration = 2600) {
  const t = $('#toast');
  t.textContent = msg;
  t.classList.remove('hidden');
  clearTimeout(toast._timer);
  toast._timer = setTimeout(() => t.classList.add('hidden'), duration);
}

async function call(cmd, args = {}) {
  try {
    return await invoke(cmd, args);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err.message || JSON.stringify(err));
    toast(msg, 6000);
    throw err;
  }
}

/* ---------------- 动态背景：时段 × 天气 ---------------- */
// 时段按本地小时判定：早上 5–10 / 中午 11–13 / 下午 14–17 / 晚上 18–4
function slotOfHour(hour) {
  if (hour >= 5 && hour < 11) return 'morning';
  if (hour >= 11 && hour < 14) return 'noon';
  if (hour >= 14 && hour < 18) return 'afternoon';
  return 'night';
}

// 自动天气的本地缓存：10 分钟内不重复请求。
let lastAutoWeather = { kind: 'sunny', label: '', place: '', at: 0 };

// 解析要用的背景天气：手动直接用配置值，auto 则取现实天气。
async function resolveWeatherKind() {
  const configured = (state.config && state.config.weather) || 'sunny';
  if (configured !== 'auto') return configured;
  if (lastAutoWeather.at && Date.now() - lastAutoWeather.at < 10 * 60_000) {
    return lastAutoWeather.kind;
  }
  try {
    const w = await invoke('current_weather');
    lastAutoWeather = {
      kind: w.kind === 'rainy' ? 'rainy' : 'sunny',
      label: w.label || '',
      place: w.place || '',
      at: Date.now(),
    };
  } catch (_) {
    // 定位或接口失败时先按晴天显示，不打断界面。
    if (!lastAutoWeather.at) lastAutoWeather = { kind: 'sunny', label: '', place: '', at: Date.now() };
  }
  return lastAutoWeather.kind;
}

// 依据当前时段 + 天气设置整窗背景（auto 时按现实天气）。
async function applyBackground() {
  const slot = slotOfHour(new Date().getHours());
  const configured = (state.config && state.config.weather) || 'sunny';
  if (configured === 'auto') {
    // 先用上次结果铺底，避免等接口时露出纯色底。
    document.body.style.backgroundImage =
      `url("assets/bg/${lastAutoWeather.kind}_${slot}.png")`;
  }
  const weather = await resolveWeatherKind();
  document.body.style.backgroundImage = `url("assets/bg/${weather}_${slot}.png")`;
}

/* ---------------- 任务队列（前端内存） ---------------- */
function addTask(name) {
  const id = `task-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  state.tasks.unshift({ id, name, status: 'running', progress: 0, detail: '排队中' });
  renderTasks();
  return id;
}
function updateTask(id, progress, detail, status) {
  const t = state.tasks.find((x) => x.id === id);
  if (!t) return;
  t.progress = progress;
  t.detail = detail;
  if (status) t.status = status;
  renderTasks();
}

/* ---------------- 路由 ---------------- */
function switchView(view) {
  if (state.view === 'lan' && view !== 'lan') stopLanPolling();
  state.view = view;
  document.querySelectorAll('.nav-btn').forEach((b) => {
    b.classList.toggle('active', b.dataset.view === view);
  });
  render();
}

function render() {
  const view = $('#view');
  switch (state.view) {
    case 'play': renderPlay(view); break;
    case 'download': renderDownload(view); break;
    case 'lan': renderLan(view); break;
    case 'settings': renderSettings(view); break;
    case 'java': renderJava(view); break;
    case 'ai': renderAi(view); break;
    case 'tasks': renderTasks(view); break;
  }
}

/* ---------------- 启动页 ---------------- */
function renderPlay(view) {
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  const instanceRows = state.localVersions
    .map((v) => `
      <div class="instance-item ${state.selectedInstance === v.id ? 'selected' : ''}" data-id="${esc(v.id)}">
        <span class="check"></span>
        <div>
          <div class="instance-name">${esc(v.name)}${v.external ? `<span class="badge-ext">外部 · ${esc(v.source || '其他启动器')}</span>` : ''}</div>
          <div class="muted">${esc(v.mc_version)} · ${esc(v.loader)}${v.loader_version ? ' ' + esc(v.loader_version) : ''}</div>
        </div>
      </div>`)
    .join('');

  const accRows = state.accounts
    .map((a) => `
      <div class="account-item ${acc && a.id === acc.id ? 'selected' : ''}" data-acc="${esc(a.id)}">
        ${avatarHtml(a, 'sm')}
        <div>
          <div class="account-name">${esc(a.name)}</div>
          <div class="account-kind">${kindLabel(a.kind)}</div>
        </div>
      </div>`)
    .join('');

  view.innerHTML = `
    <div class="play-layout">
      <aside class="account-col card">
        <div class="account-head">
          ${acc ? avatarHtml(acc) : '<span class="avatar"><i class="av-face"></i><i class="av-hat"></i></span>'}
          <div>
            <div class="account-name">${acc ? esc(acc.name) : '未登录'}</div>
            <div class="account-kind">${acc ? kindLabel(acc.kind) : '请添加账号'}</div>
          </div>
        </div>

        <div class="account-list">${accRows || '<div class="muted">暂无账号</div>'}</div>
        <div class="row">
          <button class="btn secondary" id="btn-manage-account">账号管理</button>
          <button class="btn secondary" id="btn-add-account">添加账号</button>
        </div>
        <button class="btn" id="btn-export-log">导出游戏日志</button>

        <div class="detail-box">
          <div class="detail-title">实例详情</div>
          ${instanceDetailHtml()}
        </div>

        <button class="btn secondary" id="btn-instance-mgr">实例管理</button>
        <button class="btn secondary" id="btn-instance-set">实例设置</button>
        <button class="btn" id="btn-launch">▶ 启动游戏</button>
      </aside>

      <section class="canvas-col card">
        <div class="detail-title">本机已安装版本</div>
        <div class="instance-list" style="margin-top:12px;">
          ${instanceRows || '<div class="muted">暂无已安装版本，请到下载页下载。</div>'}
        </div>
      </section>
    </div>`;

  // 事件绑定
  view.querySelectorAll('.instance-item[data-id]').forEach((el) => {
    el.addEventListener('click', () => {
      state.selectedInstance = el.dataset.id;
      renderPlay(view);
    });
  });
  view.querySelectorAll('.account-item[data-acc]').forEach((el) => {
    el.addEventListener('click', async () => {
      try {
        await call('select_account', { id: el.dataset.acc });
        state.accounts = await call('list_accounts');
        renderPlay(view);
      } catch (_) { /* 错误已提示 */ }
    });
  });
  $('#btn-manage-account').onclick = openAccountManager;
  $('#btn-add-account').onclick = addAccountDialog;
  $('#btn-export-log').onclick = () => toast('导出游戏日志：日志目录已打开（占位）');
  hydrateAvatars(view);
  $('#btn-instance-mgr').onclick = openInstanceManager;
  $('#btn-instance-set').onclick = openInstanceSettings;
  $('#btn-launch').onclick = launchSelected;
}

function instanceDetailHtml() {
  const v = state.localVersions.find((x) => x.id === state.selectedInstance);
  if (!v) return `<div class="dim">未选择实例</div>`;
  return `
    <div>模组加载器：${esc(v.loader)}</div>
    <div>加载器版本：${esc(v.loader_version || '—')}</div>
    <div>游戏版本：MC ${esc(v.mc_version)}</div>
    <div>Java：${esc(v.java || '自动检测')}</div>`;
}

/* ---------------- 实例管理（读取其他启动器游戏） ---------------- */
async function openInstanceManager() {
  let games = [];
  try {
    games = await call('list_local_versions');
    if (!state.config) state.config = await call('get_config');
  } catch (_) { return; }

  const rows = games.map((v) => `
    <div class="mgr-row">
      <div class="mgr-info">
        <div class="instance-name">${esc(v.name)}${v.external ? `<span class="badge-ext">外部 · ${esc(v.source || '其他启动器')}</span>` : ''}</div>
        <div class="muted">${esc(v.mc_version)} · ${esc(v.loader)}${v.loader_version ? ' ' + esc(v.loader_version) : ''}</div>
      </div>
      <div class="mgr-actions"><span class="dim">${v.external ? '原地读取，不占额外空间' : '已在本启动器内'}</span></div>
    </div>`).join('');

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(720px,92vw);max-height:86vh;overflow:auto;">
      <div class="modal-title">实例管理</div>
      <div class="modal-body">
        <div>
          <div class="mgr-section-title">本启动器已登记实例</div>
          <div class="mgr-list">${rows || '<div class="dim">还没有任何实例，先下载一个版本，或用下面的扫描功能接入其他启动器。</div>'}</div>
        </div>
        <div>
          <div class="mgr-section-title">其他启动器游戏</div>
          <div class="dim" style="margin-bottom:8px;">自动扫描官方启动器 / HMCL / PCL2 的 .minecraft，以及 Prism、MultiMC 的实例目录。可原地登记（直接读对方文件）或复制导入（复制版本，依赖首次启动时补齐）。</div>
          <div class="row" style="margin-bottom:8px;">
            <input type="text" id="mgr-custom-dir" placeholder="手动添加目录，例如 D:\\Minecraft\\.minecraft" style="flex:1;" />
            <button class="btn secondary" id="mgr-add-dir" style="width:auto;">添加并扫描</button>
          </div>
          <div class="dim" style="margin-bottom:6px;">目录里必须有 <code>versions</code> 文件夹；Prism / MultiMC 填单个实例目录也可以。</div>
          <div id="mgr-custom-list" class="mgr-list" style="margin-bottom:10px;"></div>
          <button class="btn secondary" id="btn-scan-others">扫描其他启动器</button>
          <div id="scan-results" class="mgr-list" style="margin-top:10px;"></div>
        </div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="mgr-close">关闭</button></div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  mask.querySelector('#mgr-close').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });

  const results = mask.querySelector('#scan-results');
  const customList = mask.querySelector('#mgr-custom-list');
  const customInput = mask.querySelector('#mgr-custom-dir');

  const renderCustomDirs = () => {
    const dirs = (state.config && state.config.extra_game_dirs) || [];
    customList.innerHTML = dirs.length
      ? dirs.map((dir) => `
        <div class="mgr-row" style="padding:6px 8px;">
          <div class="mgr-info"><div class="dim path-line" title="${esc(dir)}">${esc(dir)}</div></div>
          <div class="mgr-actions"><button class="btn secondary btn-sm" data-remove-dir="${esc(dir)}">移除</button></div>
        </div>`).join('')
      : '<div class="dim">还没有手动添加的目录。</div>';
    customList.querySelectorAll('[data-remove-dir]').forEach((btn) => {
      btn.onclick = async () => {
        btn.disabled = true;
        const dirs = ((state.config && state.config.extra_game_dirs) || [])
          .filter((d) => d !== btn.dataset.removeDir);
        await persistDirs(dirs);
        toast('已移除目录');
        scanOthers();
      };
    });
  };

  const persistDirs = async (dirs) => {
    try {
      await call('save_config', { config: { ...state.config, extra_game_dirs: dirs } });
      state.config = await call('get_config');
      renderCustomDirs();
    } catch (_) {
      renderCustomDirs();
      throw _;
    }
  };

  const scanOthers = async () => {
    results.innerHTML = '<div class="dim">正在扫描…</div>';
    let report = { games: [], roots: [], errors: [] };
    try {
      report = await call('scan_other_launchers_report');
    } catch (_) {
      results.innerHTML = '<div class="dim">扫描失败，请稍后重试。</div>';
      return;
    }
    const found = report.games || [];
    const roots = report.roots || [];
    const rootLines = roots.map((r) => `
      <div class="dim path-line" title="${esc(r.path)}">${esc(r.source)} · ${esc(r.path)} · ${r.versions} 个版本目录</div>`).join('');
    if (!found.length) {
      results.innerHTML = `
        <div class="dim" style="margin-bottom:6px;">没有找到可读取的游戏。已检查 ${roots.length} 个目录：</div>
        ${rootLines || '<div class="dim">没有扫描到任何候选目录，请在上方手动添加。</div>'}
        <div class="dim" style="margin-top:6px;">请确认填的是包含 <code>versions</code> 的目录；HMCL 便携版可以直接填 HMCL 所在文件夹，会自动向下查找。</div>`;
      return;
    }
    results.innerHTML = `<div class="dim" style="margin-bottom:6px;">已检查 ${roots.length} 个目录，找到 ${found.length} 个版本：</div>` + found.map((g) => `
      <div class="mgr-row">
        <div class="mgr-info">
          <div class="instance-name">${esc(g.name)}${g.imported ? '<span class="badge-ext">已登记</span>' : ''}${g.hasJar === false ? '<span class="badge-ext">缺少 jar</span>' : ''}</div>
          <div class="muted">${esc(g.source)} · MC ${esc(g.mc_version)} · ${esc(g.loader)}${g.loader_version ? ' ' + esc(g.loader_version) : ''} · ${g.hasJar === false ? '无法启动' : g.sizeMb + 'MB'}</div>
          <div class="dim path-line" title="${esc(g.path)}">${esc(g.path)}</div>
        </div>
        <div class="mgr-actions">
          <button class="btn secondary btn-sm" data-act="link" data-root="${esc(g.root)}" data-id="${esc(g.id)}" ${g.hasJar === false ? 'disabled' : ''}>原地登记</button>
          <button class="btn btn-sm" data-act="copy" data-root="${esc(g.root)}" data-id="${esc(g.id)}" ${g.hasJar === false ? 'disabled' : ''}>复制导入</button>
        </div>
      </div>`).join('');
    results.querySelectorAll('button[data-act]').forEach((btn) => {
      btn.onclick = async () => {
        const mode = btn.dataset.act;
        btn.disabled = true;
        try {
          const local = await call('import_external_game', { root: btn.dataset.root, id: btn.dataset.id, mode });
          toast(mode === 'link' ? `已原地登记：${local.name}` : `已复制导入：${local.name}`);
          state.localVersions = await call('list_local_versions');
          if (!state.selectedInstance) state.selectedInstance = local.id;
          closeModal();
          render();
        } catch (_) {
          btn.disabled = false;
        }
      };
    });
  };

  mask.querySelector('#mgr-add-dir').onclick = async () => {
    const raw = customInput.value.trim();
    if (!raw) { toast('请填写游戏目录'); return; }
    const dirs = (state.config && state.config.extra_game_dirs) || [];
    if (dirs.includes(raw)) { toast('这个目录已经添加过了'); return; }
    if (dirs.length >= 32) { toast('最多添加 32 个目录'); return; }
    try {
      await persistDirs([...dirs, raw]);
      customInput.value = '';
      toast('已添加目录，正在扫描…');
      await scanOthers();
    } catch (_) { /* save_config 已提示错误 */ }
  };
  customInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') mask.querySelector('#mgr-add-dir').click();
  });
  mask.querySelector('#btn-scan-others').onclick = scanOthers;
  renderCustomDirs();
  // 打开实例管理就自动扫一次，避免用户以为“添加了目录却没生效”。
  scanOthers();
}


/* ---------------- 实例设置弹窗（语言 / 跳过开场） ---------------- */
// 与 Minecraft 的 lang 代码一一对应，值直接写进 options.txt 的 lang 键。
const GAME_LANGUAGES = [
  { code: 'zh_cn', label: '简体中文' },
  { code: 'zh_tw', label: '繁體中文' },
  { code: 'en_us', label: 'English (US)' },
  { code: 'ja_jp', label: '日本語' },
  { code: 'ko_kr', label: '한국어' },
  { code: 'ru_ru', label: 'Русский' },
  { code: 'de_de', label: 'Deutsch' },
  { code: 'fr_fr', label: 'Français' },
  { code: 'es_es', label: 'Español' },
  { code: 'pt_br', label: 'Português (BR)' },
  { code: 'it_it', label: 'Italiano' },
  { code: 'pl_pl', label: 'Polski' },
  { code: 'tr_tr', label: 'Türkçe' },
  { code: 'uk_ua', label: 'Українська' },
  { code: 'vi_vn', label: 'Tiếng Việt' },
  { code: 'th_th', label: 'ไทย' },
];

// 关闭弹窗并清理遮罩。
function closeModal() {
  cancelMsAuth();
  // 可能残留多个遮罩（反复开关弹窗时），全部移除避免挡住点击。
  document.querySelectorAll('#modal-mask').forEach((m) => m.remove());
}

function closeBtnHandler(mask) {
  const btn = mask.querySelector('#acc-cancel, #set-cancel');
  if (btn) btn.onclick = () => { stopMsPoll(); closeModal(); };
}

async function openInstanceSettings() {
  const id = state.selectedInstance;
  if (!id) { toast('请先选择要设置的实例'); return; }

  let opts;
  try {
    opts = await call('get_instance_options', { versionId: id });
  } catch (_) {
    return; // 错误已由 call 提示
  }

  const optionsHtml = GAME_LANGUAGES
    .map((l) => `<option value="${esc(l.code)}" ${l.code === opts.lang ? 'selected' : ''}>${esc(l.label)} · ${esc(l.code)}</option>`)
    .join('');

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card">
      <div class="modal-title">实例设置 · ${esc(id)}</div>
      <div class="modal-body">
        <div class="field">
          <label>游戏语言</label>
          <select id="set-lang">${optionsHtml}</select>
          <div class="dim">保存后写入该实例的 options.txt，下次启动生效。</div>
        </div>
        <div class="field">
          <label>启动行为</label>
          <label class="check-row">
            <input type="checkbox" id="set-skip" ${opts.skipOnboarding ? 'checked' : ''} />
            <span>跳过首次启动的开场提示（旁白 / 无障碍选项页）</span>
          </label>
          ${opts.fileExists ? '' : '<div class="dim">该实例还没启动过，保存后会预生成 options.txt。</div>'}
        </div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="set-cancel">取消</button>
        <button class="btn" id="set-save">保存</button>
      </div>
    </div>`;

  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  document.body.appendChild(mask);

  document.getElementById('set-cancel').onclick = closeModal;
  document.getElementById('set-save').onclick = async () => {
    const lang = document.getElementById('set-lang').value;
    const skip = document.getElementById('set-skip').checked;
    try {
      await call('save_instance_options', { versionId: id, lang, skipOnboarding: skip });
      closeModal();
      toast('实例设置已保存，下次启动生效');
    } catch (_) { /* 错误已提示 */ }
  };
}

function kindLabel(kind) {
  if (kind === 'offline') return '离线登录';
  if (kind === 'microsoft') return '微软正版';
  if (kind === 'thirdparty') return '第三方外置登录';
  return '账号';
}

/* ---------------- 账号管理 ---------------- */
function shortUuid(uuid) {
  const raw = String(uuid || '').replace(/-/g, '');
  return raw ? `${raw.slice(0, 8)}…` : '—';
}

function tokenStatusText(a) {
  if (a.kind !== 'microsoft') return a.kind === 'thirdparty' ? '外置登录令牌' : '本地离线账号';
  if (!a.expires_at) return '令牌状态未知';
  const left = a.expires_at * 1000 - Date.now();
  if (left <= 0) return '令牌已过期，启动时自动续期';
  const hours = Math.floor(left / 3600_000);
  if (hours >= 48) return `令牌有效 · 剩余 ${Math.floor(hours / 24)} 天`;
  return `令牌有效 · 剩余 ${Math.max(1, hours)} 小时`;
}

function accountManagerRowsHtml() {
  if (!state.accounts.length) {
    return '<div class="dim">还没有账号。点下面的「添加账号」登录微软正版、外置登录或创建离线账号。</div>';
  }
  return state.accounts.map((a) => `
    <div class="acc-mgr-row" data-row="${esc(a.id)}">
      ${avatarHtml(a)}
      <div class="acc-mgr-main">
        <div class="acc-mgr-title">${esc(a.name)}${a.selected ? '<span class="badge-current">当前</span>' : ''}</div>
        <div class="acc-mgr-sub">${kindLabel(a.kind)} · UUID ${esc(shortUuid(a.uuid))} · ${esc(tokenStatusText(a))}</div>
        ${a.kind === 'thirdparty' && a.auth_server ? `<div class="dim path-line">${esc(a.auth_server)}</div>` : ''}
      </div>
      <div class="acc-mgr-actions">
        ${a.selected ? '' : `<button class="btn secondary btn-sm" data-act="select">设为当前</button>`}
        ${a.kind === 'microsoft' ? '<button class="btn secondary btn-sm" data-act="refresh">刷新令牌</button>' : ''}
        ${a.kind === 'offline' ? '' : '<button class="btn secondary btn-sm" data-act="avatar">刷新头像</button>'}
        <button class="btn secondary btn-sm danger" data-act="remove">删除</button>
      </div>
    </div>`).join('');
}

async function openAccountManager() {
  stopMsPoll();
  closeModal();
  try {
    state.accounts = await call('list_accounts');
  } catch (_) { return; }

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(760px,94vw);max-height:88vh;overflow:auto;">
      <div class="modal-title">账号管理</div>
      <div class="modal-body">
        <div class="dim">在这里切换当前账号、续期微软令牌、刷新头像或删除账号。令牌只保存在本机后端，不会发送给页面脚本。</div>
        <div class="acc-mgr-list" id="acc-mgr-list"></div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="acc-mgr-add">添加账号</button>
        <button class="btn secondary" id="acc-mgr-close">关闭</button>
      </div>
    </div>`;
  document.body.appendChild(mask);

  const close = () => { closeModal(); render(); };
  mask.querySelector('#acc-mgr-close').onclick = close;
  mask.querySelector('#acc-mgr-add').onclick = () => { closeModal(); addAccountDialog(); };
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });

  const list = mask.querySelector('#acc-mgr-list');
  const bindRows = () => {
    list.querySelectorAll('button[data-act]').forEach((btn) => {
      btn.onclick = async () => {
        const row = btn.closest('[data-row]');
        const id = row && row.dataset.row;
        const account = state.accounts.find((a) => a.id === id);
        const act = btn.dataset.act;
        if (!id || !account) return;

        if (act === 'select') {
          btn.disabled = true;
          try {
            await call('select_account', { id });
            await refresh();
            toast(`已切换到 ${account.name}`);
          } catch (_) { btn.disabled = false; }
          return;
        }

        if (act === 'refresh') {
          btn.disabled = true;
          btn.textContent = '刷新中…';
          try {
            const updated = await call('refresh_account', { accountId: id });
            avatarCache.delete(id);
            await refresh();
            toast(`已刷新 ${updated.name} 的微软令牌`);
          } catch (_) {
            btn.disabled = false;
            btn.textContent = '刷新令牌';
          }
          return;
        }

        if (act === 'avatar') {
          btn.disabled = true;
          btn.textContent = '获取中…';
          try {
            const url = await call('get_account_avatar', { accountId: id, force: true });
            avatarCache.set(id, url);
            applyAvatarSkin(row.querySelector('.avatar'), url);
            toast('头像已刷新');
          } catch (_) { /* 错误已提示 */ }
          btn.disabled = false;
          btn.textContent = '刷新头像';
          return;
        }

        if (act === 'remove') {
          // 不依赖 WebView 的 confirm（部分 Linux WebKit 会直接返回 false）：
          // 第一次点击变成「确认删除」，3 秒内再点一次才真正删除。
          if (btn.dataset.confirm !== '1') {
            btn.dataset.confirm = '1';
            btn.textContent = '确认删除';
            btn.classList.add('danger-solid');
            setTimeout(() => {
              if (!btn.isConnected) return;
              btn.dataset.confirm = '';
              btn.textContent = '删除';
              btn.classList.remove('danger-solid');
            }, 3000);
            return;
          }
          btn.disabled = true;
          btn.textContent = '删除中…';
          try {
            await call('remove_account', { id });
            avatarCache.delete(id);
            await refresh();
            toast('账号已删除');
          } catch (_) {
            btn.disabled = false;
            btn.textContent = '删除';
            btn.dataset.confirm = '';
            btn.classList.remove('danger-solid');
          }
        }
      };
    });
  };

  const refresh = async () => {
    state.accounts = await call('list_accounts');
    list.innerHTML = accountManagerRowsHtml();
    hydrateAvatars(list);
    bindRows();
    render();
  };

  await refresh();
}

/* ---------------- 添加账号（离线 / 第三方 / 微软） ---------------- */
let msPollTimer = null;
let msAuthSeq = 0;
let activeMsAuthId = null;

// 关闭弹窗时取消仍在等待的浏览器授权，立即释放本地回调端口。
function cancelMsAuth() {
  const id = activeMsAuthId;
  activeMsAuthId = null;
  if (!id) return;
  msAuthSeq++;
  invoke('ms_login_authorization_cancel', { loginId: id }).catch(() => {});
}

function stopMsPoll() {
  msAuthSeq++;
  if (msPollTimer) {
    clearInterval(msPollTimer);
    msPollTimer = null;
  }
}

async function addAccountDialog() {
  stopMsPoll();
  const cfg = state.config || {};
  const customClientId = (cfg.microsoft_client_id || '').trim();

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card">
      <div class="modal-title">添加账号</div>
      <div class="tabs" id="acc-tabs">
        <button class="tab active" data-tab="offline">离线登录</button>
        <button class="tab" data-tab="thirdparty">第三方登录</button>
        <button class="tab" data-tab="microsoft">微软正版</button>
      </div>
      <div class="modal-body">
        <div class="acc-pane" data-pane="offline">
          <div class="field">
            <label>玩家名（1–16 字符）</label>
            <input type="text" id="acc-name" placeholder="例如 Steve" maxlength="16" />
          </div>
          <div class="dim">离线账号仅用于单人游戏与离线服务器，UUID 由玩家名推导。</div>
        </div>

        <div class="acc-pane hidden" data-pane="thirdparty">
          <div class="field">
            <label>认证服务器地址</label>
            <input type="text" id="acc-server" placeholder="https://littleskin.cn/api/yggdrasil" />
          </div>
          <div class="field">
            <label>邮箱 / 用户名</label>
            <input type="text" id="acc-user" placeholder="you@example.com" />
          </div>
          <div class="field">
            <label>密码</label>
            <input type="password" id="acc-pass" placeholder="只在登录时使用，不会保存" />
          </div>
          <div class="dim">支持 authlib-injector / Yggdrasil 协议的外置登录服务器；密码不落盘，只保存 accessToken。</div>
        </div>

        <div class="acc-pane hidden" data-pane="microsoft">
          <div class="dim">点击「浏览器登录」会打开微软官方授权页，授权后自动返回启动器，无需输入密码。</div>
          <div id="ms-browser-box" class="ms-box hidden">
            <div>浏览器没有自动打开？<a href="#" id="ms-auth-link">点此打开微软登录页</a></div>
            <div class="dim" id="ms-browser-status">等待浏览器授权…</div>
          </div>
          <div id="ms-box" class="ms-box hidden">
            <div>在浏览器打开：<b id="ms-uri"></b></div>
            <div>输入代码：<b class="ms-code" id="ms-code"></b></div>
            <div class="ms-actions">
              <button class="btn secondary btn-sm" id="ms-open">重新打开登录页</button>
              <button class="btn secondary btn-sm" id="ms-copy">复制代码</button>
            </div>
            <div class="dim" id="ms-status">等待授权…</div>
          </div>
          <div class="row" style="margin-top:8px;">
            <button class="btn secondary btn-sm" id="ms-use-device">改用设备码登录</button>
          </div>
          <div class="dim" style="margin-top:8px;">
            ${customClientId
              ? `当前使用自定义 Client ID：${esc(customClientId)}`
              : '使用内置的 HMCL 兼容公共 Client ID；如遇微软限制，可在设置里换成自己的 Azure 应用。'}
          </div>
        </div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="acc-cancel">取消</button>
        <button class="btn" id="acc-submit">确认添加</button>
      </div>
    </div>`;
  mask.addEventListener('click', (e) => { if (e.target === mask) { stopMsPoll(); closeModal(); } });
  document.body.appendChild(mask);

  const submit = mask.querySelector('#acc-submit');
  let activeTab = 'offline';

  const syncFooter = () => {
    submit.disabled = false;
    submit.textContent = activeTab === 'microsoft' ? '浏览器登录' : '确认添加';
  };

  mask.querySelectorAll('.tab').forEach((btn) => {
    btn.onclick = () => {
      activeTab = btn.dataset.tab;
      mask.querySelectorAll('.tab').forEach((b) => b.classList.toggle('active', b === btn));
      mask.querySelectorAll('.acc-pane').forEach((p) => p.classList.toggle('hidden', p.dataset.pane !== activeTab));
      if (msPollTimer && activeTab !== 'microsoft') stopMsPoll();
      syncFooter();
    };
  });
  syncFooter();
  closeBtnHandler(mask);
  mask.querySelector('#ms-use-device').onclick = () => startMsLogin(mask, submit);

  submit.onclick = async () => {
    try {
      if (activeTab === 'offline') {
        const name = mask.querySelector('#acc-name').value.trim();
        if (!name) { toast('请输入玩家名'); return; }
        await call('add_offline_account', { name });
      } else if (activeTab === 'thirdparty') {
        const server = mask.querySelector('#acc-server').value.trim();
        const user = mask.querySelector('#acc-user').value.trim();
        const pass = mask.querySelector('#acc-pass').value;
        if (!server || !user || !pass) { toast('请填写服务器地址、账号与密码'); return; }
        submit.disabled = true;
        submit.textContent = '登录中…';
        await call('third_party_login', { server, username: user, password: pass });
      } else {
        await startMsBrowserLogin(mask, submit);
        return;
      }
      await refreshAccountsAndClose('账号已添加');
    } catch (_) {
      submit.disabled = false;
      submit.textContent = activeTab === 'microsoft' ? '浏览器登录' : '确认添加';
    }
  };
}

async function refreshAccountsAndClose(msg) {
  state.accounts = await call('list_accounts');
  closeModal();
  render();
  toast(msg);
}

// 复制设备码：优先 Clipboard API，失败时退回临时 textarea。
async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (_) { /* 部分 WebView 需要用户手势或降级方案 */ }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  } catch (_) {
    return false;
  }
}

// 调用后端用系统默认浏览器打开微软登录页；失败时保持手动复制链接。
async function openMsLoginPage(url) {
  try {
    await invoke('open_external_url', { url });
    return true;
  } catch (_) {
    return false;
  }
}

async function startMsBrowserLogin(mask, submit) {
  const box = mask.querySelector('#ms-browser-box');
  const deviceBox = mask.querySelector('#ms-box');
  const statusEl = mask.querySelector('#ms-browser-status');
  const link = mask.querySelector('#ms-auth-link');
  if (msPollTimer) stopMsPoll();
  const seq = ++msAuthSeq;

  submit.disabled = true;
  submit.textContent = '启动浏览器…';
  box.classList.remove('hidden');
  deviceBox.classList.add('hidden');
  statusEl.textContent = '正在创建微软登录会话…';

  let info;
  try {
    info = await call('ms_login_authorization_start');
  } catch (err) {
    if (seq !== msAuthSeq) return;
    statusEl.textContent = typeof err === 'string' ? err : '无法启动微软登录';
    submit.disabled = false;
    submit.textContent = '重新登录';
    return;
  }
  if (seq !== msAuthSeq) return;
  activeMsAuthId = info.loginId;

  const opened = await openMsLoginPage(info.authUrl);
  link.href = info.authUrl;
  link.onclick = (e) => { e.preventDefault(); openMsLoginPage(info.authUrl); };
  statusEl.textContent = opened
    ? '已打开系统浏览器，请在微软页面完成授权…'
    : '浏览器没有自动打开，请点击上面的链接完成授权…';
  submit.textContent = '等待浏览器授权…';

  try {
    const account = await call('ms_login_authorization_wait', { loginId: info.loginId });
    if (activeMsAuthId === info.loginId) activeMsAuthId = null;
    if (seq !== msAuthSeq) return;
    avatarCache.clear();
    await refreshAccountsAndClose(`已登录微软账号：${account.name}`);
  } catch (err) {
    if (activeMsAuthId === info.loginId) activeMsAuthId = null;
    if (seq !== msAuthSeq) return;
    statusEl.textContent = typeof err === 'string' ? err : '登录失败';
    submit.disabled = false;
    submit.textContent = '重新登录';
  }
}

async function startMsLogin(mask, submit) {
  const box = mask.querySelector('#ms-box');
  const browserBox = mask.querySelector('#ms-browser-box');
  const codeEl = mask.querySelector('#ms-code');
  const uriEl = mask.querySelector('#ms-uri');
  const statusEl = mask.querySelector('#ms-status');
  if (msPollTimer) { stopMsPoll(); }
  browserBox.classList.add('hidden');

  submit.disabled = true;
  submit.textContent = '获取代码…';
  let info;
  try {
    info = await call('ms_login_start');
  } catch (_) {
    submit.disabled = false;
    submit.textContent = '重新登录';
    return;
  }
  box.classList.remove('hidden');
  codeEl.textContent = info.userCode;
  uriEl.textContent = info.verificationUri;
  statusEl.textContent = `等待授权…（${Math.round(info.expiresIn / 60)} 分钟内有效）`;
  submit.textContent = '等待授权…';

  // 与主流启动器一致：拉起系统浏览器，并把设备码放进剪贴板。
  openMsLoginPage(info.verificationUri);
  const copied = await copyText(info.userCode);
  if (copied) statusEl.textContent = '设备码已复制，粘贴到浏览器完成授权…';

  mask.querySelector('#ms-open').onclick = () => openMsLoginPage(info.verificationUri);
  mask.querySelector('#ms-copy').onclick = async () => {
    const ok = await copyText(info.userCode);
    toast(ok ? '设备码已复制' : '复制失败，请手动选中代码');
  };

  const deadline = Date.now() + info.expiresIn * 1000;
  let interval = Math.max(2, info.interval || 5) * 1000;

  const tick = async () => {
    const left = Math.max(0, deadline - Date.now());
    if (left <= 0) {
      stopMsPoll();
      statusEl.textContent = '设备码已过期，请重新开始。';
      submit.disabled = false;
      submit.textContent = '重新开始';
      return;
    }
    const mins = Math.floor(left / 60_000);
    const secs = Math.floor((left % 60_000) / 1000);
    statusEl.textContent = `等待授权…（剩余 ${mins}:${String(secs).padStart(2, '0')}）`;
    try {
      const res = await call('ms_login_poll', { deviceCode: info.deviceCode });
      if (res.status === 'pending') {
        statusEl.textContent = `等待授权…（剩余 ${mins}:${String(secs).padStart(2, '0')}）`;
      } else if (res.status === 'slowDown') {
        interval += 3000;
        statusEl.textContent = '等待授权…（微软要求放慢轮询，已自动调整）';
      } else if (res.status === 'done') {
        stopMsPoll();
        avatarCache.clear();
        await refreshAccountsAndClose(`已登录微软账号：${res.account.name}`);
      }
    } catch (err) {
      stopMsPoll();
      statusEl.textContent = typeof err === 'string' ? err : '登录失败';
      submit.disabled = false;
      submit.textContent = '重新开始';
    }
  };
  msPollTimer = setInterval(tick, interval);
}

async function launchSelected() {
  if (!state.selectedInstance) { toast('请先选择要启动的实例'); return; }
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  const taskId = addTask('启动 ' + state.selectedInstance);
  state.activeTask = taskId;
  updateTask(taskId, 10, '正在校验依赖…', 'running');
  try {
    await call('launch_version', {
      versionId: state.selectedInstance,
      accountId: acc ? acc.id : '',
      options: {},
    });
    updateTask(taskId, 100, '游戏进程已拉起', 'done');
    toast('游戏已启动');
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '启动失败';
    updateTask(taskId, 0, msg, 'failed');
  } finally {
    state.activeTask = null;
  }
}

/* ---------------- 掏挖联机 ---------------- */
// 页面内轮询房间状态；离开页面或停止内核时必须清理。
let lanPollTimer = null;

function stopLanPolling() {
  if (lanPollTimer) {
    clearInterval(lanPollTimer);
    lanPollTimer = null;
  }
  state.lan.polling = false;
}

function lanErrText(err) {
  if (err == null) return '未知错误';
  if (typeof err === 'string') return err;
  return err.message || JSON.stringify(err);
}

function lanExceptionText(type) {
  switch (Number(type)) {
    case 0: return '无法连接房主：房间可能已关闭，或双方网络暂时不通。';
    case 1: return '与房主的连接中断了。请确认房主还在游戏里，然后重试。';
    case 2: return '房客端的联机内核崩溃了。返回大厅后重新加入即可。';
    case 3: return '房主端的联机内核崩溃了。请让房主结束房间后重新创建。';
    case 4: return '房主端的 Minecraft 服务器失联了：房主可能退出了存档。';
    case 5: return '联机协议出现异常。请更新启动器或联机内核后重试。';
    default: return '联机出现未知异常，请返回大厅后重试。';
  }
}

function lanDifficultyText(difficulty) {
  switch (String(difficulty || '').toUpperCase()) {
    case 'EASIEST': return '网络环境极佳';
    case 'SIMPLE': return '连接较容易';
    case 'MEDIUM': return '需要 NAT 打洞';
    case 'TOUGH': return '双方网络较严格，可能失败';
    default: return '正在评估网络环境';
  }
}

function lanProfilesHtml(profiles) {
  if (!Array.isArray(profiles) || !profiles.length) return '';
  const rows = profiles.map((p) => {
    const kind = p.kind === 'HOST' ? '房主' : p.kind === 'LOCAL' ? '我' : '成员';
    return `<div class="lan-member"><span class="lan-member-kind">${kind}</span><span>${esc(p.name || '匿名玩家')}</span></div>`;
  }).join('');
  return `<div class="lan-members"><div class="lan-members-title">房间成员 · ${profiles.length}</div>${rows}</div>`;
}

function lanResetButton(label = '返回大厅') {
  return `<button class="btn secondary btn-sm" data-lan-action="reset">${esc(label)}</button>`;
}

function lanInactive(text) {
  return `<div class="lan-inactive"><div class="dim">${esc(text)}</div>${lanResetButton()}</div>`;
}

function lanBusyAttr() {
  return state.lan.busy || state.lan.starting ? 'disabled' : '';
}

function paintLan() {
  if (state.view !== 'lan') return;
  const coreEl = $('#lan-core-status');
  if (!coreEl) return;

  // 模板只在首次渲染时写 disabled；状态变化后必须重新同步，否则按钮会永久禁用。
  for (const [action, disabled] of [
    ['launch', !state.selectedInstance],
    ['restart', state.lan.starting],
    ['stop', state.lan.starting],
  ]) {
    const btn = document.querySelector(`[data-lan-action="${action}"]`);
    if (btn) btn.disabled = disabled;
  }

  const rt = state.lan.runtime;
  if (state.lan.starting) {
    coreEl.innerHTML = `<span class="lan-dot busy"></span> 正在准备联机内核…
      <div class="dim">首次使用约下载 10 MB，之后直接启动</div>`;
  } else if (rt) {
    coreEl.innerHTML = `<span class="lan-dot live"></span> 内核 ${esc(rt.version)} · EasyTier ${esc(rt.easytierVersion)}
      <div class="dim">本地端口 ${esc(rt.port)} · 只监听 127.0.0.1</div>`;
  } else {
    coreEl.innerHTML = `<span class="lan-dot dead"></span> 内核未启动
      <div class="dim">进入页面会自动准备</div>`;
  }

  const alertEl = $('#lan-alert');
  if (alertEl) {
    if (state.lan.error) {
      alertEl.textContent = state.lan.error;
      alertEl.classList.remove('hidden');
    } else {
      alertEl.textContent = '';
      alertEl.classList.add('hidden');
    }
  }

  const snap = state.lan.snap;
  const st = (snap && snap.state) || '';
  const exceptionRole = state.lan.lastRole
    || ([0, 1, 2, 5].includes(Number(snap && snap.type)) ? 'guest' : 'host');
  const hostBox = $('#lan-host-status');
  const guestBox = $('#lan-guest-status');
  const invite = $('#lan-invite');
  const hostCard = $('#lan-host-card');
  const guestCard = $('#lan-guest-card');
  if (!hostBox || !guestBox) return;

  if (hostCard) hostCard.classList.toggle('active', !!st && st !== 'waiting');
  if (guestCard) guestCard.classList.toggle('active', !!st && st !== 'waiting');

  if (invite) {
    invite.disabled = !!state.lan.busy || state.lan.starting || (!!snap && st !== 'waiting');
  }

  if (!snap) {
    const waiting = state.lan.starting ? '正在准备联机内核…' : '等待联机内核启动…';
    hostBox.innerHTML = `<div class="dim">${esc(waiting)}</div>`;
    guestBox.innerHTML = `<div class="dim">${esc(waiting)}</div>`;
    return;
  }

  // 房主视角
  if (st === 'waiting') {
    hostBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot"></span> 准备就绪</div>
      <div class="dim" style="margin-top:4px;">先进入游戏存档，按 Esc → 对局域网开放，再创建房间。</div>
      <div class="lan-actions">
        <button class="btn" data-lan-action="create" ${lanBusyAttr()}>创建房间</button>
        <button class="btn secondary" data-lan-action="launch" ${state.selectedInstance ? '' : 'disabled'}>启动所选实例</button>
      </div>`;
  } else if (st === 'host-scanning') {
    hostBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot busy"></span> 正在扫描 Minecraft 局域网端口</div>
      <div class="lan-progress"><i></i></div>
      <div class="dim">请确认已经进入存档，并已“对局域网开放”。扫描到端口后会自动建房间。</div>
      <div class="lan-actions">${lanResetButton('取消')}</div>`;
  } else if (st === 'host-starting') {
    hostBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot busy"></span> 正在建立 P2P 房间</div>
      <div class="lan-progress"><i></i></div>
      <div class="dim">正在和公共节点握手、打洞，通常几秒到半分钟。</div>
      <div class="lan-actions">${lanResetButton('取消')}</div>`;
  } else if (st === 'host-ok') {
    hostBox.innerHTML = `
      <div class="lan-result-label">邀请码（发给朋友）</div>
      <div class="lan-code">${esc(snap.room || '')}</div>
      <div class="lan-actions">
        <button class="btn" data-lan-action="copy-room">复制邀请码</button>
        ${lanResetButton('结束房间')}
      </div>
      ${lanProfilesHtml(snap.profiles)}
      <div class="dim" style="margin-top:8px;">保持启动器和游戏运行；你退出存档后房间会自动关闭。</div>`;
  } else if (st.startsWith('guest')) {
    hostBox.innerHTML = lanInactive('当前正在以房客身份联机，结束当前房间后才能创建自己的房间。');
  } else if (st === 'exception' && exceptionRole !== 'guest') {
    hostBox.innerHTML = `
      <div class="lan-status-line error"><span class="lan-dot dead"></span> 联机中断</div>
      <div class="dim">${esc(lanExceptionText(snap.type))}</div>
      <div class="lan-actions">${lanResetButton()}</div>`;
  } else if (st === 'exception') {
    hostBox.innerHTML = lanInactive('当前联机已中断，返回大厅后可以重新开房。');
  }

  // 房客视角
  if (st === 'waiting') {
    guestBox.innerHTML = `
      <div class="dim" style="margin-top:8px;">粘贴房主发来的邀请码，加入后打开游戏，在多人游戏里刷新就能看到房间。</div>
      <div class="lan-actions">
        <button class="btn" data-lan-action="join" ${lanBusyAttr()}>加入房间</button>
      </div>`;
  } else if (st === 'guest-connecting') {
    guestBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot busy"></span> 正在连接房主…</div>
      <div class="lan-progress"><i></i></div>
      <div class="dim">房间：${esc(snap.room || '')}</div>
      <div class="lan-actions">${lanResetButton('取消')}</div>`;
  } else if (st === 'guest-starting') {
    guestBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot busy"></span> 正在打洞 / 建立 P2P 连接</div>
      <div class="lan-progress"><i></i></div>
      <div class="dim">房间：${esc(snap.room || '')} · ${esc(lanDifficultyText(snap.difficulty))}</div>
      <div class="lan-actions">${lanResetButton('取消')}</div>`;
  } else if (st === 'guest-ok') {
    guestBox.innerHTML = `
      <div class="lan-status-line"><span class="lan-dot live"></span> 已加入房间</div>
      <div class="lan-result-label">游戏内直连地址</div>
      <div class="lan-code small">${esc(snap.url || '127.0.0.1')}</div>
      <div class="dim">打开游戏 → 多人游戏 → 刷新，局域网列表会显示房主房间；也可以“直接连接”上面的地址。</div>
      <div class="lan-actions">
        <button class="btn" data-lan-action="copy-url">复制直连地址</button>
        ${lanResetButton('离开房间')}
      </div>
      ${lanProfilesHtml(snap.profiles)}`;
  } else if (st.startsWith('host')) {
    guestBox.innerHTML = lanInactive('当前正在以房主身份开房，结束房间后才能加入别人的房间。');
  } else if (st === 'exception' && exceptionRole === 'guest') {
    guestBox.innerHTML = `
      <div class="lan-status-line error"><span class="lan-dot dead"></span> 联机中断</div>
      <div class="dim">${esc(lanExceptionText(snap.type))}</div>
      <div class="lan-actions">${lanResetButton()}</div>`;
  } else if (st === 'exception') {
    guestBox.innerHTML = lanInactive('当前联机已中断，返回大厅后可以重新加入。');
  }
}

function renderLan(view) {
  stopLanPolling();
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  if (!state.lan.player) state.lan.player = acc ? acc.name : '';

  view.innerHTML = `
    <div class="lan-page">
      <section class="lan-hero card">
        <div>
          <div class="lan-title-row">
            <h2>掏挖联机</h2>
            <span class="lan-badge">P2P · 不走中转服务器</span>
          </div>
          <div class="lan-sub">
            基于开源 Terracotta | 陶瓦联机内核（EasyTier）。房主和房客点对点直连；
            公共节点只协助握手和 NAT 穿透，不转发游戏流量。
          </div>
        </div>
        <div class="lan-core" id="lan-core-status"></div>
      </section>

      <section class="lan-toolbar card">
        <div class="field">
          <label>玩家显示名</label>
          <input type="text" id="lan-player" maxlength="32" placeholder="例如 Steve" value="${esc(state.lan.player)}" />
        </div>
        <div class="lan-toolbar-actions">
          <button class="btn secondary btn-sm" data-lan-action="launch" ${state.selectedInstance ? '' : 'disabled'}>启动所选实例</button>
          <button class="btn secondary btn-sm" data-lan-action="restart">重启内核</button>
          <button class="btn secondary btn-sm" data-lan-action="open-dir">内核目录</button>
          <button class="btn secondary btn-sm" data-lan-action="stop">停止联机</button>
        </div>
      </section>

      <div id="lan-alert" class="lan-alert hidden"></div>

      <div class="lan-grid">
        <section class="lan-role-card card" id="lan-host-card">
          <div class="lan-role-head">
            <span class="lan-role-icon">房</span>
            <div>
              <h3>我是房主</h3>
              <div class="dim">我开世界，朋友加进来</div>
            </div>
          </div>
          <ol class="lan-steps">
            <li><b>进入游戏存档</b>，按 Esc → 对局域网开放。</li>
            <li>点「创建房间」，把邀请码发给朋友。</li>
            <li>朋友加入后，保持游戏和启动器运行。</li>
          </ol>
          <div class="lan-status" id="lan-host-status"></div>
        </section>

        <section class="lan-role-card card" id="lan-guest-card">
          <div class="lan-role-head">
            <span class="lan-role-icon guest">客</span>
            <div>
              <h3>我是房客</h3>
              <div class="dim">输入邀请码进朋友的世界</div>
            </div>
          </div>
          <div class="field guest-invite-field" style="margin-top:10px;">
            <label>房主发来的邀请码</label>
            <input type="text" id="lan-invite" maxlength="30" spellcheck="false"
              placeholder="U/XXXX-XXXX-XXXX-XXXX" autocomplete="off" />
          </div>
          <div class="lan-status" id="lan-guest-status"></div>
        </section>
      </div>

      <div class="lan-footnote">
        <span>掏挖联机内核：Terracotta | 陶瓦联机 v0.4.2（AGPL-3.0，未修改的独立进程） · EasyTier。</span>
        <button data-lan-action="project">项目与开源许可</button>
        <span>P2P 稳定性取决于双方 NAT / 网络环境；公共节点不中转游戏流量。</span>
      </div>
    </div>`;

  const playerInput = view.querySelector('#lan-player');
  playerInput.addEventListener('input', () => {
    state.lan.player = playerInput.value;
  });
  const inviteInput = view.querySelector('#lan-invite');
  inviteInput.addEventListener('input', () => {
    inviteInput.value = inviteInput.value.toUpperCase();
  });

  view.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-lan-action]');
    if (!btn || btn.disabled) return;
    const action = btn.dataset.lanAction;
    if (action === 'create') createLanRoom();
    else if (action === 'join') joinLanRoom();
    else if (action === 'reset') resetLanRoom();
    else if (action === 'copy-room') copyLanText((state.lan.snap && state.lan.snap.room) || '', '邀请码已复制');
    else if (action === 'copy-url') copyLanText((state.lan.snap && state.lan.snap.url) || '127.0.0.1', '直连地址已复制');
    else if (action === 'launch') launchForLan();
    else if (action === 'restart') restartLanCore();
    else if (action === 'stop') stopLanCore();
    else if (action === 'open-dir') call('lan_open_core_dir').catch(() => {});
    else if (action === 'project') call('lan_open_project_page').catch(() => {});
  });

  paintLan();
  if (state.lan.runtime) {
    refreshLanState().then(startLanPolling);
  } else {
    ensureLanCore();
  }
}

async function copyLanText(text, successMessage) {
  if (!text) {
    toast('还没有可复制的内容');
    return;
  }
  const ok = await copyText(text);
  toast(ok ? successMessage : '复制失败，请手动选中文本');
}

async function ensureLanCore() {
  if (state.lan.starting) return;
  state.lan.starting = true;
  state.lan.error = '';
  paintLan();
  try {
    const runtime = await invoke('lan_ensure_started');
    state.lan.runtime = runtime;
    state.lan.failures = 0;
    state.lan.starting = false;
    await refreshLanState();
    startLanPolling();
  } catch (err) {
    state.lan.starting = false;
    state.lan.runtime = null;
    state.lan.error = lanErrText(err);
    paintLan();
  }
}

async function refreshLanState() {
  if (state.lan.polling || state.view !== 'lan') return;
  state.lan.polling = true;
  try {
    const snap = await invoke('lan_state');
    state.lan.snap = snap;
    state.lan.failures = 0;
    // 连接恢复后清掉“内核没响应”，但保留开房/加入失败等操作提示。
    if (!state.lan.starting && state.lan.error.startsWith('掏挖联机内核没有响应')) {
      state.lan.error = '';
    }
  } catch (err) {
    state.lan.failures += 1;
    if (state.lan.failures >= 3) {
      state.lan.error = `掏挖联机内核没有响应：${lanErrText(err)}`;
    }
  } finally {
    state.lan.polling = false;
    paintLan();
  }
}

function startLanPolling() {
  if (lanPollTimer) clearInterval(lanPollTimer);
  lanPollTimer = setInterval(() => {
    if (state.view !== 'lan') {
      stopLanPolling();
      return;
    }
    refreshLanState();
  }, 800);
}

async function createLanRoom() {
  if (state.lan.busy || state.lan.starting) return;
  state.lan.busy = true;
  state.lan.lastRole = 'host';
  state.lan.error = '';
  paintLan();
  try {
    const player = (($('#lan-player') || {}).value || '').trim();
    state.lan.snap = await call('lan_create_room', { player });
    startLanPolling();
  } catch (err) {
    state.lan.error = lanErrText(err);
  } finally {
    state.lan.busy = false;
    paintLan();
  }
}

async function joinLanRoom() {
  if (state.lan.busy || state.lan.starting) return;
  const input = $('#lan-invite');
  const room = ((input && input.value) || '').trim();
  if (!room) {
    toast('请先粘贴房主发来的邀请码');
    return;
  }
  state.lan.busy = true;
  state.lan.lastRole = 'guest';
  state.lan.error = '';
  paintLan();
  try {
    const player = (($('#lan-player') || {}).value || '').trim();
    state.lan.snap = await call('lan_join_room', { room, player });
    if (input) input.value = room.toUpperCase();
    startLanPolling();
  } catch (err) {
    state.lan.error = lanErrText(err);
  } finally {
    state.lan.busy = false;
    paintLan();
  }
}

async function resetLanRoom() {
  if (state.lan.busy) return;
  state.lan.busy = true;
  paintLan();
  try {
    await call('lan_reset');
    state.lan.snap = await call('lan_state');
    state.lan.lastRole = '';
    state.lan.error = '';
  } catch (err) {
    state.lan.error = lanErrText(err);
  } finally {
    state.lan.busy = false;
    paintLan();
  }
}

async function stopLanCore(silent = false) {
  if (state.lan.starting) return;
  stopLanPolling();
  try {
    await call('lan_stop');
  } catch (err) {
    if (!silent) state.lan.error = lanErrText(err);
  }
  state.lan.runtime = null;
  state.lan.snap = null;
  state.lan.failures = 0;
  state.lan.busy = false;
  state.lan.lastRole = '';
  if (!silent) state.lan.error = '';
  paintLan();
}

async function restartLanCore() {
  if (state.lan.starting) return;
  await stopLanCore(true);
  await ensureLanCore();
}

async function launchForLan() {
  if (!state.selectedInstance) {
    toast('请先在启动页选择要启动的实例');
    return;
  }
  await launchSelected();
  toast('进入存档后按 Esc → 对局域网开放，再点创建房间');
}

/* ---------------- 下载页 ---------------- */
const DL_CATEGORIES = [
  { key: 'game', label: '游戏下载' },
  { key: 'modpack', label: '整合包下载' },
  { key: 'mod', label: '模组下载' },
  { key: 'shader', label: '光影下载' },
  { key: 'resourcepack', label: '资源包下载' },
  { key: 'world', label: '世界下载' },
  { key: 'loader', label: '加载器下载' },
];

function renderDownload(view) {
  const catBtns = DL_CATEGORIES.map((c) =>
    `<button class="cat-btn ${state.dlCategory === c.key ? 'active' : ''}" data-cat="${c.key}">${c.label}</button>`
  ).join('');

  view.innerHTML = `
    <div class="dl-layout">
      <aside class="dl-cats">${catBtns}</aside>
      <section class="dl-main card">
        <div class="search-row">
          <input type="text" id="dl-search" placeholder="搜索…" />
          <select id="dl-source">
            <option value="modrinth" ${state.dlSource === 'modrinth' ? 'selected' : ''}>Modrinth</option>
            <option value="curseforge" ${state.dlSource === 'curseforge' ? 'selected' : ''}>CurseForge</option>
          </select>
          <select id="dl-type">
            <option value="">全部类型</option>
            <option value="release">正式版</option>
            <option value="snapshot">快照版</option>
          </select>
          <button class="btn" id="dl-search-btn" style="width:auto;">搜索</button>
        </div>
        <div class="entry-list" id="dl-list"></div>
      </section>
    </div>`;

  view.querySelectorAll('.cat-btn').forEach((b) => {
    b.addEventListener('click', () => {
      state.dlCategory = b.dataset.cat;
      state.entries = [];
      // Modrinth 没有世界分类，切到世界时自动改用 CurseForge。
      if (state.dlCategory === 'world') state.dlSource = 'curseforge';
      renderDownload(view);
      loadDownloadEntries();
    });
  });
  $('#dl-source').onchange = () => {
    state.dlSource = $('#dl-source').value;
    loadDownloadEntries();
  };
  $('#dl-search-btn').onclick = loadDownloadEntries;
  // 游戏 / 加载器分类不涉及内容来源，隐藏来源下拉；
  // 正式版 / 快照下拉只对游戏版本有意义。
  const sourceSel = $('#dl-source');
  if (state.dlCategory === 'game' || state.dlCategory === 'loader') {
    sourceSel.style.display = 'none';
  }
  const typeSel = $('#dl-type');
  if (state.dlCategory !== 'game') typeSel.style.display = 'none';
  const searchInput = $('#dl-search');
  const labels = {
    game: '搜索游戏版本…', modpack: '搜索整合包…', mod: '搜索模组…',
    shader: '搜索光影…', resourcepack: '搜索资源包…', world: '搜索世界/存档…',
  };
  searchInput.placeholder = labels[state.dlCategory] || '搜索…';
  loadDownloadEntries();
}

async function loadDownloadEntries() {
  const list = $('#dl-list');
  if (!list) return;
  state.loading = true;
  list.innerHTML = `<div class="loading-text">正在加载…</div><div class="loading-bar"></div>`;

  try {
    if (state.dlCategory === 'game') {
      const manifest = await call('get_manifest');
      const typeFilter = $('#dl-type').value;
      const kw = $('#dl-search').value.trim().toLowerCase();
      state.entries = manifest
        .filter((v) => (!typeFilter || v.version_type === typeFilter))
        .filter((v) => !kw || v.id.toLowerCase().includes(kw));
    } else if (state.dlCategory === 'loader') {
      await renderLoaderPanel(list);
      state.loading = false;
      return;
    } else {
      const kw = $('#dl-search').value.trim();
      state.entries = await call('search_content', {
        kind: state.dlCategory,
        query: kw,
        loader: '',
        source: state.dlSource,
      });
    }
    renderEntryList(list);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '加载失败，请稍后重试';
    list.innerHTML = `<div class="muted">${esc(msg)}</div>`;
  }
  state.loading = false;
}

function renderEntryList(list) {
  if (!state.entries.length) {
    list.innerHTML = `<div class="muted">没有匹配的条目。</div>`;
    return;
  }
  const contentKind = ['mod', 'modpack', 'shader', 'resourcepack', 'world'].includes(state.dlCategory);
  list.innerHTML = state.entries.map((e) => {
    const title = esc(e.id || e.title);
    const sub = esc(e.mc_version || e.entry_sub || e.author || e.release_time || '');
    const tag = esc(e.version_type || e.kind || '');
    // 原版版本没有图标，内容条目才有；图标加载失败时回落到方块占位。
    const icon = e.icon_url
      ? `<img class="entry-icon" data-icon="${esc(e.icon_url)}" alt="" loading="lazy" />`
      : '<div class="cube"></div>';
    let action = '';
    if (state.dlCategory === 'game') {
      action = `<button class="btn secondary" style="width:auto;" data-dl="${esc(e.id)}">下载</button>`;
    } else if (contentKind && e.project_id) {
      action = `<button class="btn secondary" style="width:auto;" data-content="${esc(e.project_id)}">下载</button>`;
    }
    return `
      <div class="entry">
        ${icon}
        <div class="entry-main">
          <div class="entry-title">${title}</div>
          <div class="entry-sub">${sub}</div>
        </div>
        ${tag ? `<span class="entry-tag">${tag}</span>` : ''}
        ${action}
      </div>`;
  }).join('');

  // 直接加载失败时改用后端代取（部分 CDN 会拦 Referer），仍失败则显示占位方块。
  list.querySelectorAll('img[data-icon]').forEach((img) => {
    const url = img.dataset.icon;
    img.addEventListener('error', async () => {
      if (img.dataset.retried) {
        img.replaceWith(Object.assign(document.createElement('div'), { className: 'cube' }));
        return;
      }
      img.dataset.retried = '1';
      try {
        img.src = await call('fetch_icon', { url });
      } catch (_) {
        img.replaceWith(Object.assign(document.createElement('div'), { className: 'cube' }));
      }
    });
    img.src = url;
  });

  list.querySelectorAll('[data-dl]').forEach((btn) => {
    btn.onclick = () => downloadVersion(btn.dataset.dl);
  });

  list.querySelectorAll('[data-content]').forEach((btn) => {
    btn.onclick = () => {
      const entry = state.entries.find((e) => e.project_id === btn.dataset.content);
      if (entry) openContentVersions(entry, btn);
    };
  });
}

// 选择版本并下载到当前选中的实例。模组/整合包会额外标注加载器是否匹配。
async function openContentVersions(entry, trigger) {
  const instanceId = state.selectedInstance;
  if (!instanceId) {
    toast('请先在启动页选择一个实例，内容会安装到该实例');
    return;
  }
  const inst = state.localVersions.find((v) => v.id === instanceId);
  if (!inst) {
    toast('找不到当前实例，请重新选择');
    return;
  }
  const kind = entry.kind || state.dlCategory;
  const source = state.dlSource;
  trigger.disabled = true;
  trigger.textContent = '读取版本…';
  let versions = [];
  try {
    versions = await call('content_versions', {
      projectId: entry.project_id,
      source,
      kind,
      mcVersion: inst.mc_version || '',
      loader: inst.loader || '',
    });
  } catch (err) {
    trigger.disabled = false;
    trigger.textContent = '下载';
    const msg = typeof err === 'string' ? err : (err && err.message) || '读取版本失败';
    toast(msg, 6000);
    return;
  }
  trigger.disabled = false;
  trigger.textContent = '下载';

  if (!versions.length) {
    toast('没有找到可下载的版本');
    return;
  }
  const compatible = versions.filter((v) => v.compatible).length;
  const versionRows = versions.slice(0, 60).map((v) => {
    const date = (v.date || '').slice(0, 10);
    const details = [v.mc_version, v.loader].filter(Boolean).map(esc).join(' · ');
    return `
      <div class="mgr-row" style="align-items:flex-start;">
        <div class="mgr-info" style="min-width:0;">
          <div class="instance-name" style="font-size:13px;">${esc(v.name || v.file_name)}</div>
          <div class="muted">${details || '版本信息未标注'}${date ? ` · ${esc(date)}` : ''}</div>
          <div class="dim path-line" title="${esc(v.file_name)}">${esc(v.file_name)}</div>
        </div>
        <div class="mgr-actions">
          ${v.compatible ? '<span class="badge-ext">匹配当前实例</span>' : '<span class="dim">可能不兼容</span>'}
          <button class="btn ${v.compatible ? '' : 'secondary'} btn-sm" data-dl-version="${esc(v.version_id)}">下载</button>
        </div>
      </div>`;
  }).join('');

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(760px,94vw);max-height:86vh;overflow:auto;">
      <div class="modal-title">下载 ${esc(entry.title || entry.project_id)}</div>
      <div class="modal-body">
        <div class="dim" style="margin-bottom:8px;">
          目标实例：<b>${esc(inst.name)}</b>（MC ${esc(inst.mc_version)} · ${esc(inst.loader)}${inst.loader_version ? ' ' + esc(inst.loader_version) : ''}）
          · 来源：${source === 'curseforge' ? 'CurseForge' : 'Modrinth'}
        </div>
        ${compatible
          ? `<div class="dim" style="margin-bottom:8px;">有 ${compatible} 个版本与当前实例匹配，已排在前面。</div>`
          : `<div class="dim" style="margin-bottom:8px;color:#f0a35e;">没有与当前实例完全匹配的版本；仍可手动选择，但游戏可能无法加载。</div>`}
        ${kind === 'modpack' ? '<div class="dim" style="margin-bottom:8px;">整合包会下载到实例的 modpacks 目录，不会自动解压安装。</div>' : ''}
        ${kind === 'world' ? '<div class="dim" style="margin-bottom:8px;">世界压缩包会解压到目标实例的 saves 目录，可直接在游戏里打开。</div>' : ''}
        ${kind === 'mod' && inst.loader === 'Vanilla' ? '<div class="dim" style="margin-bottom:8px;color:#f0a35e;">当前是 Vanilla 实例，没有安装模组加载器；模组放进 mods 也不会生效。</div>' : ''}
        <div class="mgr-list">${versionRows}</div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="content-close">关闭</button></div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  mask.querySelector('#content-close').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });

  mask.querySelectorAll('[data-dl-version]').forEach((btn) => {
    btn.onclick = async () => {
      const versionId = btn.dataset.dlVersion;
      btn.disabled = true;
      btn.textContent = '下载中…';
      try {
        const path = await call('download_content', {
          projectId: entry.project_id,
          versionId,
          kind,
          source,
          instanceId,
        });
        const name = String(path).split(/[\\/]/).pop();
        toast(`已下载：${name}`);
        close();
      } catch (err) {
        btn.disabled = false;
        btn.textContent = '下载';
        const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
        toast(msg, 6000);
      }
    };
  });
}

async function downloadVersion(versionId) {
  const taskId = addTask('下载 ' + versionId);
  state.activeTask = taskId;
  updateTask(taskId, 5, '正在拉取版本信息…', 'running');
  try {
    const local = await call('download_version', { versionId });
    state.localVersions = await call('list_local_versions');
    state.selectedInstance = local.id;
    updateTask(taskId, 100, '下载完成', 'done');
    toast(`版本 ${versionId} 下载完成`);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
    updateTask(taskId, 0, msg, 'failed');
  } finally {
    state.activeTask = null;
  }
}

/* 加载器面板 */
async function renderLoaderPanel(list) {
  list.innerHTML = `
    <div class="form-grid">
      <div class="field">
        <label>MC 版本</label>
        <input type="text" id="loader-mc" placeholder="例如 1.20.1" value="${state.loader.mcVersion}" />
      </div>
      <div class="row">
        <select id="loader-type">
          <option value="fabric">Fabric</option>
          <option value="quilt">Quilt</option>
          <option value="forge">Forge</option>
          <option value="neoforge">NeoForge</option>
          <option value="liteloader">LiteLoader</option>
        </select>
        <button class="btn secondary" id="loader-list-btn" style="width:auto;">拉取版本</button>
      </div>
      <div class="entry-list" id="loader-versions"></div>
    </div>`;

  $('#loader-list-btn').onclick = async () => {
    const mc = $('#loader-mc').value.trim();
    const type = $('#loader-type').value;
    if (!mc) { toast('请填写 MC 版本'); return; }
    state.loader.mcVersion = mc;
    const vlist = $('#loader-versions');
    vlist.innerHTML = `<div class="loading-text">正在拉取…</div><div class="loading-bar"></div>`;
    try {
      state.loader.versions = await call('list_loader', { loader: type, mcVersion: mc });
      vlist.innerHTML = state.loader.versions.map((v) => `
        <div class="entry">
          <div class="entry-main">
            <div class="entry-title">${esc(v.version)}</div>
            <div class="entry-sub">${esc(v.mc_version)}${v.stable ? ' · 稳定' : ''}</div>
          </div>
          <button class="btn secondary" style="width:auto;" data-loader="${esc(v.version)}">安装</button>
        </div>`).join('') || '<div class="muted">无可用版本</div>';
      vlist.querySelectorAll('[data-loader]').forEach((b) => {
        b.onclick = () => installLoader(type, mc, b.dataset.loader);
      });
    } catch (_) {
      vlist.innerHTML = `<div class="muted">拉取失败</div>`;
    }
  };
}

async function installLoader(type, mc, loaderVersion) {
  const taskId = addTask(`安装 ${type} ${loaderVersion}`);
  updateTask(taskId, 20, '正在登记加载器实例…', 'running');
  try {
    await call('install_loader', { loader: type, mcVersion: mc, loaderVersion });
    state.localVersions = await call('list_local_versions');
    updateTask(taskId, 100, '安装完成', 'done');
    toast('加载器安装完成');
  } catch (_) {
    updateTask(taskId, 0, '安装失败', 'failed');
  }
}

/* ---------------- 设置页 ---------------- */
function renderSettings(view) {
  const c = state.config || {};
  // 旧版只有一个 download_threads；升级时按最多 8 展示，避免 256×256 的连接数。
  const legacyThreads = Math.min(Number(c.download_threads) || 4, 8);
  view.innerHTML = `
    <div class="card form-grid">
      <h3>启动器设置</h3>
      <div class="row">
        <div class="field" style="flex:1;">
          <label>单文件分片线程数（1–256）</label>
          <input type="number" id="cfg-file-threads" value="${c.download_file_threads || legacyThreads}" min="1" max="256" />
          <div class="dim">一个大文件（游戏 jar、JRE 包）内部按 Range 切成多少片同时下。</div>
        </div>
        <div class="field" style="flex:1;">
          <label>多文件并发线程数（1–256）</label>
          <input type="number" id="cfg-task-threads" value="${c.download_task_threads || legacyThreads}" min="1" max="256" />
          <div class="dim">依赖库／资源文件同时下载多少个文件。</div>
        </div>
      </div>
      <div class="dim" id="cfg-thread-total"></div>
      <div class="row">
        <div class="field" style="flex:1;">
          <label>最小内存（MB）</label>
          <input type="number" id="cfg-minmem" value="${c.min_memory_mb ?? 512}" />
        </div>
        <div class="field" style="flex:1;">
          <label>最大内存（MB）</label>
          <input type="number" id="cfg-maxmem" value="${c.max_memory_mb ?? 2048}" />
        </div>
      </div>
      <div class="field">
        <label>附加 JVM 参数</label>
        <textarea id="cfg-jvm" placeholder="-XX:+G1GC …">${esc(c.jvm_args || '')}</textarea>
      </div>
      <div class="field">
        <label>背景天气（时段按当前时间自动切换）</label>
        <select id="cfg-weather">
          <option value="sunny" ${(c.weather || 'sunny') === 'sunny' ? 'selected' : ''}>晴天</option>
          <option value="rainy" ${c.weather === 'rainy' ? 'selected' : ''}>雨天</option>
          <option value="auto" ${c.weather === 'auto' ? 'selected' : ''}>自动（按现实天气）</option>
        </select>
        <div class="dim">
          自动模式按公网 IP 定位，再用 Open-Meteo 取实时天气：雨、雪、雷、冰雹用雨天图，其余用晴天图；每 10 分钟更新一次，取不到时回落为晴天。
          ${c.weather === 'auto' && lastAutoWeather.label
            ? `<br>当前：${esc(lastAutoWeather.place ? lastAutoWeather.place + ' · ' : '')}${esc(lastAutoWeather.label)}（${lastAutoWeather.kind === 'rainy' ? '用雨天背景' : '用晴天背景'}）`
            : ''}
        </div>
      </div>
      <div class="field">
        <label>额外扫描的其他启动器游戏目录（每行一个）</label>
        <textarea id="cfg-extra-dirs" placeholder="/home/you/.minecraft&#10;D:\\Minecraft\\.minecraft&#10;/home/you/.local/share/PrismLauncher/instances/1.20.1">${esc((c.extra_game_dirs || []).join('\n'))}</textarea>
        <div class="dim">
          填写包含 <code>versions</code> 文件夹的游戏根目录，也可以填 Prism / MultiMC 的单个实例目录。
          保存后到「实例管理」点「扫描其他启动器」即可接入；手动添加的目录会标为「自定义目录」。
        </div>
      </div>
      <div class="field">
        <label>微软登录 Client ID（可选，留空用内置）</label>
        <input type="text" id="cfg-msid" value="${esc(c.microsoft_client_id || '')}" placeholder="留空使用内置公共 Client ID" />
        <div class="dim">
          默认使用 HMCL 正式版同款公共 Client ID，开箱即可浏览器登录。若你想用自己注册的 Azure 应用，
          账户类型选「个人 Microsoft 账户」，开启「允许公共客户端流」，把客户端 ID 填到这里覆盖内置值。
        </div>
      </div>
      <button class="btn" id="cfg-save" style="width:auto;">保存设置</button>
    </div>`;

  const syncThreadTotal = () => {
    const f = Number($('#cfg-file-threads').value) || 0;
    const t = Number($('#cfg-task-threads').value) || 0;
    const el = $('#cfg-thread-total');
    if (!el) return;
    const total = f * t;
    el.textContent = `峰值连接数约 ${total} 个（${t} 个文件 × 每个 ${f} 片）。设得太高可能被下载源限速，建议合计不超过 64。`;
    el.style.color = total > 64 ? '#f0a35e' : '';
  };
  $('#cfg-file-threads').oninput = syncThreadTotal;
  $('#cfg-task-threads').oninput = syncThreadTotal;
  syncThreadTotal();

  $('#cfg-save').onclick = async () => {
    const fileThreads = Number($('#cfg-file-threads').value);
    const taskThreads = Number($('#cfg-task-threads').value);
    const minMem = Number($('#cfg-minmem').value);
    const maxMem = Number($('#cfg-maxmem').value);
    if (!Number.isInteger(fileThreads) || fileThreads < 1 || fileThreads > 256) { toast('单文件分片线程数需为 1–256 的整数'); return; }
    if (!Number.isInteger(taskThreads) || taskThreads < 1 || taskThreads > 256) { toast('多文件并发线程数需为 1–256 的整数'); return; }
    if (!Number.isInteger(minMem) || minMem <= 0 || !Number.isInteger(maxMem) || maxMem <= 0) { toast('内存需为正整数 MB'); return; }
    if (minMem > maxMem) { toast('最小内存不能大于最大内存'); return; }
    const extraDirs = [...new Set($('#cfg-extra-dirs').value
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean))];
    const next = {
      ...state.config,
      download_threads: taskThreads,
      download_file_threads: fileThreads,
      download_task_threads: taskThreads,
      min_memory_mb: minMem,
      max_memory_mb: maxMem,
      jvm_args: $('#cfg-jvm').value,
      weather: $('#cfg-weather').value,
      microsoft_client_id: $('#cfg-msid').value.trim(),
      extra_game_dirs: extraDirs,
    };
    await call('save_config', { config: next });
    state.config = await call('get_config');
    await applyBackground();
    if (next.weather === 'auto' && lastAutoWeather.label) {
      toast(`已启用自动天气：${lastAutoWeather.place ? lastAutoWeather.place + ' · ' : ''}${lastAutoWeather.label}`);
    } else if (next.weather === 'auto') {
      toast('设置已保存；自动天气暂未取到，先按晴天显示');
    } else {
      toast('设置已保存');
    }
  };
}

/* ---------------- Java 页 ---------------- */
async function renderJava(view) {
  view.innerHTML = `
    <div class="card form-grid">
      <h3>Java 运行时</h3>
      <div class="field">
        <label>自定义 Java 路径（留空自动检测）</label>
        <input type="text" id="java-custom" placeholder="/usr/lib/jvm/…/bin/java" />
      </div>
      <div class="row">
        <button class="btn secondary" id="java-detect" style="width:auto;">重新检测</button>
        <button class="btn" id="java-dl-8" style="width:auto;">下载 JRE 8</button>
        <button class="btn" id="java-dl-17" style="width:auto;">下载 JRE 17</button>
        <button class="btn" id="java-dl-21" style="width:auto;">下载 JRE 21</button>
      </div>
      <div class="entry-list" id="java-list"><div class="loading-text">正在检测…</div></div>
    </div>`;

  const refresh = async () => {
    const list = $('#java-list');
    try {
      const entries = await call('detect_java');
      list.innerHTML = entries.map((j) => `
        <div class="entry">
          <div class="entry-main">
            <div class="entry-title">Java ${esc(j.major)} · ${esc(j.version)}</div>
            <div class="entry-sub">${esc(j.path)}</div>
          </div>
        </div>`).join('') || '<div class="muted">未检测到 Java</div>';
    } catch (_) { list.innerHTML = '<div class="muted">检测失败</div>'; }
  };
  $('#java-detect').onclick = refresh;
  const dl = (major) => async () => {
    const taskId = addTask(`下载 JRE ${major}`);
    try { await call('download_jre', { major }); updateTask(taskId, 100, '完成', 'done'); }
    catch (_) { updateTask(taskId, 0, '失败', 'failed'); }
  };
  $('#java-dl-8').onclick = dl(8);
  $('#java-dl-17').onclick = dl(17);
  $('#java-dl-21').onclick = dl(21);
  refresh();
}

/* ---------------- AI 设置页 ---------------- */
function renderAi(view) {
  const c = state.config || {};
  view.innerHTML = `
    <div class="card form-grid">
      <h3>启动器 AI 设置</h3>
      <div class="field">
        <label>接口地址</label>
        <input type="text" id="ai-endpoint" placeholder="https://api.openai.com/v1" value="${esc(c.ai_endpoint || '')}" />
      </div>
      <div class="field">
        <label>API Key</label>
        <input type="password" id="ai-key" placeholder="sk-…" value="${esc(c.ai_key || '')}" />
      </div>
      <div class="field">
        <label>模型名</label>
        <input type="text" id="ai-model" placeholder="gpt-4o-mini" value="${esc(c.ai_model || '')}" />
      </div>
      <button class="btn" id="ai-save" style="width:auto;">保存配置</button>
      <div class="field">
        <label>对话助手</label>
        <textarea id="ai-input" placeholder="输入消息…"></textarea>
      </div>
      <div class="row">
        <button class="btn" id="ai-send" style="width:auto;">发送</button>
      </div>
      <div class="entry-list" id="ai-log"></div>
    </div>`;

  $('#ai-save').onclick = async () => {
    const next = {
      ...state.config,
      ai_endpoint: $('#ai-endpoint').value,
      ai_key: $('#ai-key').value,
      ai_model: $('#ai-model').value,
    };
    await call('save_config', { config: next });
    state.config = await call('get_config');
    toast('AI 配置已保存');
  };
  $('#ai-send').onclick = sendAi;
}

async function sendAi() {
  const input = $('#ai-input');
  const log = $('#ai-log');
  const msg = input.value.trim();
  if (!msg) return;
  log.innerHTML += `<div class="entry"><div class="entry-main"><div class="entry-title">我</div><div class="entry-sub">${esc(msg)}</div></div></div>`;
  input.value = '';
  const btn = $('#ai-send');
  if (btn) btn.disabled = true;
  try {
    const reply = await call('ai_chat', { message: msg });
    log.innerHTML += `<div class="entry"><div class="entry-main"><div class="entry-title">AI</div><div class="entry-sub">${esc(reply)}</div></div></div>`;
  } catch (err) {
    const text = err && err.message ? err.message : '回复失败';
    log.innerHTML += `<div class="entry"><div class="entry-main"><div class="entry-title">AI</div><div class="entry-sub">${esc(text)}</div></div></div>`;
  } finally {
    if (btn) btn.disabled = false;
    log.scrollTop = log.scrollHeight;
  }
}

/* ---------------- 任务页 ---------------- */
function renderTasks(view) {
  if (view) {
    view.innerHTML = `
      <div class="card">
        <h3>后台任务列表</h3>
        <div class="task-list" id="task-list" style="margin-top:12px;"></div>
      </div>`;
  }
  const box = $('#task-list');
  if (!box) return;
  box.innerHTML = state.tasks.map((t) => `
    <div class="task">
      <div class="task-head">
        <span>${esc(t.name)}</span>
        <span>${t.status === 'done' ? '完成' : t.status === 'failed' ? '失败' : '进行中'} ${esc(t.progress)}%</span>
      </div>
      <div class="progress"><i style="width:${esc(t.progress)}%"></i></div>
      <div class="task-detail">${esc(t.detail)}</div>
    </div>`).join('') || '<div class="muted">暂无后台任务</div>';
}

/* ---------------- 初始化 ---------------- */
async function init() {
  document.querySelectorAll('.nav-btn').forEach((b) => {
    b.addEventListener('click', () => switchView(b.dataset.view));
  });

  // 后端依赖下载进度：驱动当前任务的进度条。
  const tauriEvent = (window.__TAURI__ && window.__TAURI__.event) || null;
  if (tauriEvent) {
    tauriEvent.listen('provision-progress', (e) => {
      const p = (e && e.payload) || {};
      const id = state.activeTask;
      if (!id) return;
      const total = p.total || 0;
      const done = p.done || 0;
      const pct = total > 0 ? Math.min(95, 10 + Math.round((done / total) * 85)) : 50;
      updateTask(id, pct, `${p.stage || '下载中'} ${done}/${total}`, 'running');
    }).catch(() => { /* 权限缺失时忽略，不影响主流程 */ });
  }

  try {
    state.config = await call('get_config');
    state.accounts = await call('list_accounts');
    state.localVersions = await call('list_local_versions');
  } catch (_) { /* 占位容错 */ }
  applyBackground();
  // 每分钟检查时段变化，跨时段自动切换背景。
  setInterval(applyBackground, 60_000);
  render();
}

init();
