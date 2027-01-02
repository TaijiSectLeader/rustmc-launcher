/* MC 天气启动器 —— 前端逻辑（全新重写） */

const tauriCore = (window.__TAURI__ && window.__TAURI__.core) || window.__TAURI__ || {};
const { invoke } = tauriCore;

/* ---------------- 全局状态 ---------------- */
const state = {
  view: 'play',
  accounts: [],
  localVersions: [],
  selectedInstance: null,
  // 启动页实例列表：搜索、排序与最近启动时间
  instanceQuery: '',
  instanceSort: 'recent',
  lastPlayed: loadLastPlayed(),
  config: null,
  tasks: [],
  // 下载页
  dlCategory: 'game',
  dlSource: 'modrinth',
  dlMcVersion: '',
  dlLoader: '',
  dlSort: 'relevance',
  dlVersionTouched: false,
  dlVersionInstance: null,
  dlLoaderInstance: null,
  entries: [],
  loading: false,
  dlSelected: new Set(),
  dlBatchBusy: false,
  loader: { mcVersion: '', versions: [], selected: '' },
  activeTask: null,
  // 录屏（桌面全屏录制）
  recording: {
    info: null,
    files: [],
    busy: false,
    error: '',
    lastActive: false,
    settings: { fps: 30, quality: 'medium', resolution: 'original' },
  },
  activeJobIds: [],
  taskChannels: {},
  downloadQueue: [],
  taskJobs: {},
  // 依赖供给事件应归到哪个任务：game/loader/modpack/launch。
  provisionChannel: '',
  dockOpen: true,
  launchProgress: { active: false, pct: 0, text: '' },
  launcherVersion: '',
  isPro: false,
  updateChecking: false,
  aiLog: [],
  // 音乐播放器：本地音乐库（默认读取系统音乐文件夹）、歌词与播放状态
  music: {
    ready: false,
    loading: false,
    error: '',
    defaultDir: '',
    library: null,
    tracks: [],
    query: '',
    currentPath: '',
    currentIndex: -1,
    playing: false,
    currentTime: 0,
    duration: 0,
    seeking: false,
    volume: loadMusicVolume(),
    shuffle: false,
    repeat: 'all',
    lyrics: null,
    lyricsLoading: false,
    activeLyric: -1,
    cover: '',
    seq: 0,
    pendingRestore: '',
    lastErrorToast: 0,
    // 在线搜歌与下载：打开音乐页默认展示在线搜歌，并自动加载当前平台的热门歌曲
    onlineMode: true,
    platform: 'netease',
    onlineQuery: '',
    onlineResults: [],
    onlineSearched: false,
    onlineLoading: false,
    onlineError: '',
    onlineNotice: '',
    onlineSeq: 0,
    hotPlatform: '',
    onlineDownloading: {},
    // 在线直接播放（不下载）：当前播放的在线歌曲与流序号
    onlineCurrent: null,
    onlineStreamSeq: 0,
    // 音乐账号（网易云扫码登录，状态由后端加密保存）
    account: null,
    accountLoading: false,
  },
  // 启动防抖：避免连续点击拉起多个游戏实例
  launching: false,
  lastLaunchId: '',
  lastLaunchAt: 0,
  // 独立服务器
  servers: [],
  serverSelected: '',
  serverStatus: null,
  serverTab: 'console',
  serverFiles: { mods: [], plugins: [] },
  serverLog: [],
  serverLogPaused: false,
  serverCmdHistory: [],
  serverCmdIndex: -1,
  serverVersions: [],
  serverLoaded: false,
  serverProps: [],
  serverPropsLoaded: false,
  serverFilesLoaded: { mods: false, plugins: false },
  // 服务器 AI 修复：按服务器保存对话、上下文与附加外部文件
  serverAi: null,
  serverBackups: [],
  serverBackupsLoaded: false,
  serverPlayers: null,
  serverPlayersLoaded: false,
  serverPoll: null,
  serverProgressText: '',
  serverWasReady: false,
  serverRoomInfo: null,
  serverGuestRoom: null,
  // 服务器全服音乐
  serverMusic: null,
  serverMusicServerId: '',
  serverMusicLoading: false,
  serverMusicBusy: false,
  serverMusicBusyKind: '',
  serverMusicBusyLabel: '',
  serverMusicSettingsOpen: false,
  serverMusicLastTrackId: '',
  serverMusicBaseAt: 0,
  serverMusicSearch: {
    platform: 'netease',
    query: '热门歌曲',
    results: [],
    searched: false,
    loading: false,
    error: '',
    notice: '',
    seq: 0,
    adding: {},
  },
  // 联机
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

// 录屏设置保存在本机浏览器存储里；后端只接收本次录制的参数。
try {
  const savedRec = JSON.parse(localStorage.getItem('mcw.recording.settings') || '{}');
  if ([30, 60].includes(Number(savedRec.fps))) state.recording.settings.fps = Number(savedRec.fps);
  if (['high', 'medium', 'low'].includes(savedRec.quality)) state.recording.settings.quality = savedRec.quality;
  if (['original', '1080p', '720p', '480p'].includes(savedRec.resolution)) state.recording.settings.resolution = savedRec.resolution;
} catch (_) { /* 忽略本地存储异常 */ }

// 记住上次选择的在线音乐平台。
try {
  const savedMusicPlatform = localStorage.getItem('mcw.music.platform');
  if (['netease', 'kuwo', 'kugou'].includes(savedMusicPlatform)) {
    state.music.platform = savedMusicPlatform;
  }
} catch (_) { /* 忽略本地存储不可用 */ }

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

// 列表里显示已安装文件时用短名（去掉 .jar），比版本哈希好认。
function shortFileName(name) {
  return String(name || '').replace(/\.(jar|zip|disabled)$/i, '');
}

function toast(msg, duration = 2600) {
  const t = $('#toast');
  t.textContent = msg;
  t.classList.remove('hidden');
  clearTimeout(toast._timer);
  toast._timer = setTimeout(() => t.classList.add('hidden'), duration);
}

// 应用内确认框。原生 window.confirm 在 WebKitGTK 下会先显示、却立刻返回 true，
// 导致“二次确认”形同虚设，所以统一用这个 Promise 版本等用户真正点按钮。
function askConfirm(title, message, confirmText = '继续') {
  return new Promise((resolve) => {
    const overlay = document.createElement('div');
    overlay.className = 'modal-mask';
    overlay.innerHTML = `
      <div class="modal-card" style="width:min(560px,92vw);">
        <div class="modal-title">${esc(title)}</div>
        <div class="modal-body">
          <div style="white-space:pre-wrap;line-height:1.7;">${esc(message)}</div>
        </div>
        <div class="modal-actions">
          <button class="btn secondary" data-confirm="no">取消</button>
          <button class="btn" data-confirm="yes">${esc(confirmText)}</button>
        </div>
      </div>`;
    document.body.appendChild(overlay);
    const finish = (value) => {
      document.removeEventListener('keydown', onKey);
      overlay.remove();
      resolve(value);
    };
    const onKey = (e) => {
      if (e.key === 'Escape') finish(false);
      if (e.key === 'Enter') finish(true);
    };
    document.addEventListener('keydown', onKey);
    overlay.querySelector('[data-confirm="no"]').onclick = () => finish(false);
    overlay.querySelector('[data-confirm="yes"]').onclick = () => finish(true);
    overlay.addEventListener('click', (e) => {
      if (e.target === overlay) finish(false);
    });
    overlay.querySelector('[data-confirm="yes"]').focus();
  });
}

async function call(cmd, args = {}) {
  try {
    return await invoke(cmd, args);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err.message || JSON.stringify(err));
    // 搜索被新输入取代是正常流程，不弹错误提示；调用方会静默丢弃旧结果。
    if (!String(msg).includes('搜索已取消')) toast(msg, 6000);
    throw err;
  }
}

// 前端诊断日志：排查「点启动没反应」时把关键步骤写到 logs/launcher-diag.log。
// 写日志失败一律吞掉，绝不影响正常流程。
function uiDiag(line) {
  try {
    const p = invoke('ui_diag', { line: String(line) });
    if (p && p.catch) p.catch(() => {});
  } catch (_) { /* 忽略 */ }
}
window.addEventListener('error', (e) => {
  uiDiag(`[ui] JS 异常: ${(e && e.message) || e.type || 'unknown'} @${(e && e.filename) || ''}:${(e && e.lineno) || 0}`);
});
window.addEventListener('unhandledrejection', (e) => {
  const r = e && e.reason;
  uiDiag(`[ui] 未处理的 Promise 异常: ${(r && (r.message || r)) || 'unknown'}`);
});

/* ---------------- 动态背景：时段 × 天气 ---------------- */
// 时段按本地小时判定：早上 5–10 / 中午 11–13 / 下午 14–17 / 晚上 18–4
function slotOfHour(hour) {
  if (hour >= 5 && hour < 11) return 'morning';
  if (hour >= 11 && hour < 14) return 'noon';
  if (hour >= 14 && hour < 18) return 'afternoon';
  return 'night';
}

// 背景天气种类，与 assets/bg 下的文件名前缀、后端 WeatherNow.kind 一一对应。
const WEATHER_OPTIONS = [
  ['sunny', '晴天'],
  ['cloudy', '阴天'],
  ['rainy', '雨天'],
  ['snowy', '雪天'],
  ['sandstorm', '沙尘暴'],
  ['frost', '霜冻'],
  ['thunderstorm', '雷暴'],
  ['blizzard', '暴风雪'],
  ['hail', '冰雹'],
  ['windy', '大风'],
  ['foggy', '大雾'],
];
const WEATHER_LABELS = Object.fromEntries(WEATHER_OPTIONS);
const WEATHER_KIND_SET = new Set(WEATHER_OPTIONS.map(([kind]) => kind));

function normalizeWeatherKind(kind) {
  return WEATHER_KIND_SET.has(kind) ? kind : 'sunny';
}

function weatherKindLabel(kind) {
  return WEATHER_LABELS[normalizeWeatherKind(kind)] || '晴天';
}

// 自动天气缓存：每分钟重新取一次，天气变化能及时反映到背景。
// 设备坐标缓存 30 分钟，避免每分钟都触发浏览器定位授权。
let lastAutoWeather = { kind: 'sunny', label: '', place: '', at: 0 };
let geoCache = { lat: null, lon: null, at: 0 };

function deviceCoords() {
  if (geoCache.lat !== null && Date.now() - geoCache.at < 30 * 60_000) {
    return Promise.resolve({ latitude: geoCache.lat, longitude: geoCache.lon });
  }
  if (!navigator.geolocation) return Promise.resolve(null);
  return new Promise((resolve) => {
    navigator.geolocation.getCurrentPosition(
      (pos) => {
        geoCache = {
          lat: pos.coords.latitude,
          lon: pos.coords.longitude,
          at: Date.now(),
        };
        resolve({ latitude: geoCache.lat, longitude: geoCache.lon });
      },
      () => resolve(null),
      { timeout: 6000, maximumAge: 30 * 60_000 },
    );
  });
}

// 解析要用的背景天气：手动直接用配置值，auto 则按设备定位 > 配置城市 > 公网 IP。
async function resolveWeatherKind(force = false) {
  const configured = (state.config && state.config.weather) || 'sunny';
  if (configured !== 'auto') return normalizeWeatherKind(configured);
  if (!force && lastAutoWeather.at && Date.now() - lastAutoWeather.at < 55_000) {
    return lastAutoWeather.kind;
  }
  try {
    const coords = await deviceCoords();
    const w = coords
      ? await invoke('current_weather_at', { latitude: coords.latitude, longitude: coords.longitude })
      : await invoke('current_weather');
    lastAutoWeather = {
      kind: normalizeWeatherKind(w.kind),
      label: w.label || '',
      place: w.place || '',
      at: Date.now(),
    };
  } catch (_) {
    // 接口失败时保留上次结果；第一次失败才回落晴天，避免闪成错误天气。
    if (!lastAutoWeather.at) {
      lastAutoWeather = { kind: 'sunny', label: '', place: '', at: Date.now() };
    }
  }
  return lastAutoWeather.kind;
}

// 依据当前时段 + 天气设置整窗背景（auto 时每分钟重新检测）。
async function applyBackground() {
  const slot = slotOfHour(new Date().getHours());
  const configured = (state.config && state.config.weather) || 'sunny';
  if (configured === 'auto') {
    // 先用上次结果铺底，避免等接口时露出纯色底。
    document.body.style.backgroundImage =
      `url("assets/bg/${lastAutoWeather.kind}_${slot}.webp")`;
  }
  const weather = await resolveWeatherKind(true);
  document.body.style.backgroundImage = `url("assets/bg/${weather}_${slot}.webp")`;
  // 设置页开着时同步刷新“当前天气”文案。
  if (state.view === 'settings' && document.getElementById('weather-now')) {
    document.getElementById('weather-now').textContent = lastAutoWeather.label
      ? `${lastAutoWeather.place ? lastAutoWeather.place + ' · ' : ''}${lastAutoWeather.label}`
      : '暂未取到天气';
  }
}

/* ---------------- 任务队列（前端内存） ---------------- */
function formatBytes(n) {
  const v = Number(n) || 0;
  if (v < 1024) return `${v} B`;
  if (v < 1024 * 1024) return `${(v / 1024).toFixed(1)} KB`;
  if (v < 1024 * 1024 * 1024) return `${(v / 1024 / 1024).toFixed(1)} MB`;
  return `${(v / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

function formatDuration(ms) {
  const sec = Math.max(0, Math.round((Number(ms) || 0) / 1000));
  if (sec < 60) return `${sec} 秒`;
  return `${Math.floor(sec / 60)} 分 ${sec % 60} 秒`;
}

// 原版下载的依赖库、资源索引、资源文件是三次独立 run_jobs。
// 按阶段映射到 6%→95%，任务栏百分比只前进不回退。
function provisionPercent(stage, done, total, base = 6, cap = 95) {
  if (!total) return base;
  const ratio = Math.max(0, Math.min(1, done / total));
  const span = Math.max(0, cap - base);
  // 依赖库占前 40%，资源索引是一个短阶段，资源文件占后半段。
  // 加载器安装会给 base=55，避免从加载器阶段的进度倒退回 6%。
  if (stage.includes('资源索引')) return Math.min(cap, base + Math.round(span * 0.40));
  if (stage.includes('资源文件')) {
    return Math.min(cap, base + Math.round(span * 0.45 + ratio * span * 0.50));
  }
  return Math.min(cap, base + Math.round(ratio * span * 0.40));
}

// 后端按文件完成上报字节数；前端按两次上报的差值估算速度。
// 文件很小、上报很密时先累积，间隔超过 0.4 秒再采样，避免速度乱跳。
function applyTaskBytes(t, done, total) {
  const d = Math.max(0, Number(done) || 0);
  const phaseTotal = Math.max(0, Number(total) || 0);
  const now = Date.now();
  // 原版游戏下载分“依赖库 → 资源索引 → 资源文件”多个批次，
  // 每批都从 0 重新计数。检测到换批时把上一批的总量累计到 bytesBase，
  // 任务栏显示的“已下载/总量”就不会突然缩水。
  const newPhase = phaseTotal > 0 && t.bytesTotal > 0
    && ((t.bytesPhaseTotal > 0 && phaseTotal < t.bytesPhaseTotal * 0.8) || d < (t.bytesDone || 0));
  if (newPhase) {
    t.bytesBase = (t.bytesBase || 0) + t.bytesTotal;
    t.bytesDone = d;
    t.bytesPhaseTotal = phaseTotal;
    t.bytesTotal = t.bytesBase + phaseTotal;
    t.bytesAt = now;
    t.speed = 0;
    return;
  }
  if (phaseTotal > 0) {
    t.bytesPhaseTotal = phaseTotal;
    t.bytesTotal = (t.bytesBase || 0) + phaseTotal;
  }
  if (d < (t.bytesDone || 0)) {
    t.bytesDone = d;
    t.bytesAt = now;
    t.speed = 0;
    return;
  }
  if (d > (t.bytesDone || 0)) {
    if (t.bytesAt && now - t.bytesAt >= 400) {
      const sample = (d - t.bytesDone) * 1000 / (now - t.bytesAt);
      t.speed = t.speed > 0 ? t.speed * 0.55 + sample * 0.45 : sample;
      t.bytesAt = now;
    } else if (!t.bytesAt) {
      t.bytesAt = now;
    }
    t.bytesDone = d;
  }
}

function addTask(name, channel = '') {
  const id = `task-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  state.tasks.unshift({
    id, name, channel, status: 'running', progress: 0, detail: '排队中',
    createdAt: Date.now(), finishedAt: 0, speed: 0, bytesDone: 0, bytesTotal: 0, bytesBase: 0, bytesPhaseTotal: 0, bytesAt: 0,
    error: '',
  });
  state.dockOpen = true;
  renderTasks();
  renderTaskDock();
  return id;
}

function updateTask(id, progress, detail, status, bytes = null) {
  const t = state.tasks.find((x) => x.id === id);
  if (!t) return;
  // 同一任务分多个阶段时只允许前进，避免后端换批把 95% 打回 30%。
  t.progress = Math.max(t.progress || 0, Math.max(0, Math.min(100, Math.round(progress || 0))));
  t.detail = detail;
  if (status) t.status = status;
  if (status === 'failed') t.error = detail || t.error || '';
  if (status === 'running') t.error = '';
  if (bytes) applyTaskBytes(t, bytes.done, bytes.total);
  if (status === 'done' || status === 'failed' || status === 'cancelled') {
    t.finishedAt = Date.now();
    t.speed = 0;
  }
  renderTasks();
  renderTaskDock();
}

// 后台任务：统一下载入口。任务在右下角任务栏持续显示，
// 和 HMCL / PCL2 / Prism 一样不强制跳离当前页面，用户可以继续浏览。
function startTask(name, channel, detail = '正在排队…', cancelable = false) {
  const id = addTask(name, channel);
  state.taskChannels[channel] = id;
  state.activeTask = id;
  const task = state.tasks.find((t) => t.id === id);
  if (task) task.cancelable = cancelable;
  updateTask(id, 1, detail, 'running');
  toast(`已开始：${name}（右下角任务栏可查看进度）`, 4200);
  return id;
}

function finishTask(channel, progress, detail, status = 'done', notify = '') {
  const id = state.taskChannels[channel];
  if (id) updateTask(id, progress, detail, status);
  if (state.taskChannels[channel]) delete state.taskChannels[channel];
  if (state.activeTask === id) state.activeTask = null;
  if (notify) toast(notify, 5000);
}

/* ---------------- 下载队列 ----------------
 * 前端串行队列：任务用可序列化的描述（type + 参数）表示，排队中的任务写入
 * localStorage，重启启动器后继续执行；正在执行的任务无法跨进程恢复，重启后
 * 会标记为“上次退出时中断”，保留重试入口。
 */
const QUEUE_STORAGE_KEY = 'mcw.downloadQueue.v1';

function persistDownloadQueue() {
  try {
    const pending = state.downloadQueue.map((job) => {
      const saved = state.taskJobs[job.id];
      if (!saved || !saved.job) return null;
      return {
        id: job.id,
        name: saved.name,
        channel: saved.channel,
        detail: saved.detail,
        createdAt: saved.createdAt,
        job: saved.job,
      };
    }).filter(Boolean);
    const active = state.activeJobIds.map((id) => {
      const saved = state.taskJobs[id];
      if (!saved || !saved.job) return null;
      return {
        id,
        name: saved.name,
        channel: saved.channel,
        detail: saved.detail,
        createdAt: saved.createdAt,
        job: saved.job,
      };
    }).filter(Boolean);
    if (!pending.length && !active.length) {
      localStorage.removeItem(QUEUE_STORAGE_KEY);
    } else {
      localStorage.setItem(QUEUE_STORAGE_KEY, JSON.stringify({ version: 2, pending, active }));
    }
  } catch (_) {
    // 隐私模式 / 存储被禁用时队列仍可工作，只是不跨重启恢复。
  }
}

function enqueueTask(name, channel, detail, job) {
  if (!job || !job.type) throw new Error('任务缺少可执行描述');
  const id = addTask(name, channel);
  const task = state.tasks.find((t) => t.id === id);
  if (task) task.cancelable = true;
  updateTask(id, 0, detail || '排队中', 'queued');
  state.taskJobs[id] = {
    name,
    channel,
    detail: detail || '排队中',
    createdAt: Date.now(),
    job,
  };
  state.downloadQueue.push({ id, channel, detail: detail || '排队中' });
  persistDownloadQueue();
  renderTasks();
  renderTaskDock();
  pumpDownloadQueue();
  return id;
}

const QUEUE_MAX_CONCURRENT = 2;

async function pumpDownloadQueue() {
  // 最多两个任务并行，但同一个 channel（例如两个内容都写同一实例）必须串行，
  // 否则会同时改同一个 mods 目录 / 任务进度条。
  while (state.activeJobIds.length < QUEUE_MAX_CONCURRENT && state.downloadQueue.length) {
    const index = state.downloadQueue.findIndex((job) => !state.taskChannels[job.channel]);
    if (index < 0) break;
    const [job] = state.downloadQueue.splice(index, 1);
    if (!job) break;
    const task = state.tasks.find((t) => t.id === job.id);
    if (!task || task.status === 'failed' || task.status === 'cancelled') {
      continue;
    }
    state.activeJobIds.push(job.id);
    state.taskChannels[job.channel] = job.id;
    state.activeTask = job.id;
    runQueuedJob(job);
  }
}

async function runQueuedJob(job) {
  updateTask(job.id, 1, job.detail, 'running');
  persistDownloadQueue();
  try {
    const saved = state.taskJobs[job.id];
    if (!saved || !saved.job) throw new Error('任务已失效');
    await runTaskJob(saved.job, job.id);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '任务失败';
    const current = state.tasks.find((t) => t.id === job.id);
    if (current && current.status === 'running') {
      if (isCancelError(msg)) {
        updateTask(job.id, current.progress || 0, '已取消', 'cancelled');
      } else {
        updateTask(job.id, 0, msg, 'failed');
        toast(`${job.detail ? job.detail + '：' : ''}${msg}`, 8000);
      }
    }
  } finally {
    if (state.taskChannels[job.channel] === job.id) delete state.taskChannels[job.channel];
    if (state.activeTask === job.id) state.activeTask = null;
    state.activeJobIds = state.activeJobIds.filter((id) => id !== job.id);
    const current = state.tasks.find((t) => t.id === job.id);
    if (current && current.status === 'done') delete state.taskJobs[job.id];
    persistDownloadQueue();
    pumpDownloadQueue();
  }
}

function cancelQueuedTask(taskId) {
  const index = state.downloadQueue.findIndex((j) => j.id === taskId);
  if (index < 0) {
    toast('这个任务已经开始，请使用“取消”中断下载');
    return;
  }
  state.downloadQueue.splice(index, 1);
  updateTask(taskId, 0, '已取消', 'cancelled');
  delete state.taskJobs[taskId];
  persistDownloadQueue();
  toast('已取消排队任务');
}

async function cancelTask(taskId) {
  const task = state.tasks.find((t) => t.id === taskId);
  if (!task) return;
  if (task.status === 'queued') {
    cancelQueuedTask(taskId);
    return;
  }
  if (task.status !== 'running') return;
  updateTask(taskId, task.progress || 0, '正在取消…', 'running');
  try {
    const accepted = await call('cancel_task', { taskId });
    if (!accepted) toast('任务可能已经完成，无法取消', 5000);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '取消失败';
    toast(msg, 6000);
  }
}

function isCancelError(err) {
  const msg = typeof err === 'string' ? err : (err && err.message) || '';
  return msg.includes('任务已取消') || msg.toLowerCase().includes('cancel');
}

function retryTask(taskId) {
  const saved = state.taskJobs[taskId];
  const task = state.tasks.find((t) => t.id === taskId);
  if (!saved || !saved.job || !task) {
    toast('这个任务缺少重试信息，请重新发起', 5000);
    return;
  }
  task.status = 'queued';
  task.progress = 0;
  task.detail = saved.detail || '排队中';
  task.finishedAt = 0;
  task.cancelable = true;
  state.downloadQueue.push({ id: taskId, channel: saved.channel, detail: task.detail });
  persistDownloadQueue();
  renderTasks();
  renderTaskDock();
  pumpDownloadQueue();
  toast('已重新加入队列');
}

/* 可序列化任务执行器：队列持久化后只保存 job 描述，重启时按描述重建执行流程。 */
async function runTaskJob(job, taskId) {
  switch (job.type) {
    case 'content_update': {
      await call('update_instance_content', {
        instanceId: job.instanceId,
        kind: job.kind,
        projectId: job.projectId,
        versionId: job.versionId,
        source: job.source,
        oldName: job.oldName,
        taskId,
      });
      updateTask(taskId, 100, `已更新到 ${job.latestName || job.versionId}`, 'done');
      toast(`已更新：${job.oldName}`, 5000);
      const mask = document.querySelector(`#modal-mask[data-content-instance="${job.instanceId}"]`);
      if (mask) {
        mask.dispatchEvent(new CustomEvent('mcw-content-updated', {
          detail: { instanceId: job.instanceId, kind: job.kind, name: job.oldName },
        }));
      }
      break;
    }
    case 'content_export': {
      const args = {
        projectId: job.projectId,
        versionId: job.versionId,
        kind: job.kind,
        source: job.source,
        taskId,
      };
      // 新任务会带上点击时选择的保存位置；旧队列任务没有这个字段时后端回退默认下载目录。
      if (job.savePath) args.savePath = job.savePath;
      const path = await call('download_content_export', args);
      const name = String(path).split(/[\\/]/).pop();
      updateTask(taskId, 100, `已保存到本地：${path}`, 'done');
      toast(`${contentKindLabel(job.kind)}已保存到本地：${name}`, 6000);
      break;
    }
    case 'content_install': {
      // 新版计划弹窗会带上用户勾选的前置；AI / 旧任务没有这个字段时走原来的自动补全。
      const path = Array.isArray(job.dependencies)
        ? await call('download_content_selected', {
          projectId: job.projectId,
          versionId: job.versionId,
          kind: job.kind,
          source: job.source,
          instanceId: job.instanceId,
          dependencies: job.dependencies,
          taskId,
        })
        : await call('download_content', {
          projectId: job.projectId,
          versionId: job.versionId,
          kind: job.kind,
          source: job.source,
          instanceId: job.instanceId,
          taskId,
          withDependencies: job.withDependencies !== false,
        });
      const name = String(path).split(/[\\/]/).pop();
      updateTask(taskId, 100, `已安装到实例：${name}`, 'done');
      toast(`${contentKindLabel(job.kind)}下载完成：${name}`, 5000);
      break;
    }
    case 'content_install_server': {
      const path = Array.isArray(job.dependencies)
        ? await call('download_content_selected', {
          projectId: job.projectId,
          versionId: job.versionId,
          kind: job.kind,
          source: job.source,
          serverId: job.serverId,
          dependencies: job.dependencies,
          taskId,
        })
        : await call('download_content_server', {
          projectId: job.projectId,
          versionId: job.versionId,
          kind: job.kind,
          source: job.source,
          serverId: job.serverId,
          taskId,
          withDependencies: job.withDependencies !== false,
        });
      const name = String(path).split(/[\\/]/).pop();
      updateTask(taskId, 100, `已安装到服务器 mods：${name}`, 'done');
      toast(`${contentKindLabel(job.kind)}已安装到服务器：${name}`, 6000);
      if (state.serverFilesLoaded) state.serverFilesLoaded.mods = false;
      break;
    }
    case 'modpack_install': {
      state.provisionChannel = 'modpack';
      try {
        const local = await call('install_modpack', {
          projectId: job.projectId,
          versionId: job.versionId,
          source: job.source,
          taskId,
        });
        state.localVersions = await call('list_local_versions');
        state.selectedInstance = local.id;
        updateTask(taskId, 100, '整合包安装完成，已加入启动页实例列表', 'done');
        toast(`整合包已安装：${local.name}（可到启动页选择）`, 5000);
        render();
      } finally {
        state.provisionChannel = '';
      }
      break;
    }
    case 'local_modpack_install': {
      state.provisionChannel = 'modpack';
      try {
        const local = await call('install_local_modpack', { path: job.path, taskId });
        state.localVersions = await call('list_local_versions');
        state.selectedInstance = local.id;
        updateTask(taskId, 100, '整合包安装完成，已加入启动页实例列表', 'done');
        toast(`整合包已安装：${local.name}（可到启动页选择）`, 5000);
        render();
      } finally {
        state.provisionChannel = '';
      }
      break;
    }
    case 'url_modpack_fetch': {
      // 先下载并解析整合包，弹出确认窗口；用户点“确认安装”后才会创建实例。
      state.provisionChannel = 'modpack';
      let info;
      try {
        info = await call('fetch_modpack_url', { url: job.url, taskId });
      } finally {
        state.provisionChannel = '';
      }
      updateTask(taskId, 100, `已下载并解析：${info.name}（等待确认安装）`, 'done');
      toast('整合包下载完成，请确认安装信息', 5000);
      showModpackPreview(info);
      break;
    }
    default:
      throw new Error(`未知任务类型：${job.type}`);
  }
}

function restoreDownloadQueue() {
  let saved = null;
  try {
    const raw = localStorage.getItem(QUEUE_STORAGE_KEY);
    if (!raw) return;
    saved = JSON.parse(raw);
  } catch (_) {
    return;
  }
  if (!saved || (saved.version !== 1 && saved.version !== 2)) return;
  const interrupted = Array.isArray(saved.active)
    ? saved.active
    : (saved.active && saved.active.id ? [saved.active] : []);
  let restored = 0;
  for (const item of saved.pending || []) {
    if (!item || !item.id || !item.job) continue;
    if (state.tasks.some((t) => t.id === item.id)) continue;
    state.tasks.push({
      id: item.id,
      name: item.name || '下载任务',
      channel: item.channel || 'content',
      status: 'queued',
      cancelable: true,
      progress: 0,
      detail: '排队中（已从上次退出恢复）',
      createdAt: item.createdAt || Date.now(),
      finishedAt: 0,
      speed: 0,
      bytesDone: 0,
      bytesTotal: 0,
      bytesBase: 0,
      bytesPhaseTotal: 0,
      bytesAt: 0,
    });
    state.taskJobs[item.id] = {
      name: item.name || '下载任务',
      channel: item.channel || 'content',
      detail: item.detail || '排队中',
      createdAt: item.createdAt || Date.now(),
      job: item.job,
    };
    state.downloadQueue.push({ id: item.id, channel: item.channel || 'content', detail: item.detail || '排队中' });
    restored += 1;
  }
  for (const item of interrupted) {
    if (!item || !item.id || !item.job) continue;
    if (!state.tasks.some((t) => t.id === item.id)) {
      state.tasks.push({
        id: item.id,
        name: item.name || '下载任务',
        channel: item.channel || 'content',
        status: 'failed',
        progress: 0,
        detail: '上次退出时任务中断，可点重试',
        createdAt: item.createdAt || Date.now(),
        finishedAt: Date.now(),
        speed: 0,
        bytesDone: 0,
        bytesTotal: 0,
        bytesBase: 0,
        bytesPhaseTotal: 0,
        bytesAt: 0,
      });
      state.taskJobs[item.id] = {
        name: item.name || '下载任务',
        channel: item.channel || 'content',
        detail: item.detail || '排队中',
        createdAt: item.createdAt || Date.now(),
        job: item.job,
      };
    }
  }
  if (restored || state.tasks.length) {
    persistDownloadQueue();
    renderTasks();
    renderTaskDock();
  }
  if (state.downloadQueue.length) {
    toast(`已恢复 ${state.downloadQueue.length} 个排队任务`, 5000);
    setTimeout(() => pumpDownloadQueue(), 300);
  }
}

function updateChannelTask(channel, pct, detail, status = 'running') {
  const id = state.taskChannels[channel];
  if (!id) return;
  updateTask(id, pct, detail, status);
}

/* ---------------- 右下角任务栏（HMCL 风格） ---------------- */
function taskStatusText(t) {
  if (t.status === 'done') return '已完成';
  if (t.status === 'failed') return '失败';
  if (t.status === 'cancelled') return '已取消';
  if (t.status === 'queued') return '排队中';
  return `${t.progress}%`;
}

function taskByteLine(t) {
  if (!t.bytesTotal) return '';
  const done = (t.bytesBase || 0) + (t.bytesDone || 0);
  const parts = [`${formatBytes(done)} / ${formatBytes(t.bytesTotal)}`];
  if (t.status === 'running' && t.speed > 0) parts.push(`${formatBytes(t.speed)}/s`);
  return parts.join(' · ');
}

function renderTaskDock() {
  let root = document.getElementById('task-dock');
  if (!root) {
    root = document.createElement('div');
    root.id = 'task-dock';
    root.className = 'task-dock hidden';
    document.body.appendChild(root);
  }
  // 启动任务在启动页已有独立进度条；任务页也不再重复显示浮层。
  const tasks = state.tasks.filter((t) => t.channel !== 'launch');
  const running = tasks.filter((t) => t.status === 'running');
  const latestDone = tasks.find((t) => t.status !== 'running');
  const recentlyDone = latestDone && Date.now() - latestDone.finishedAt < 8000;
  const show = tasks.length > 0 && state.view !== 'tasks' && (running.length > 0 || recentlyDone);
  root.classList.toggle('hidden', !show);
  if (!show) return;

  const rows = tasks.slice(0, 3).map((t) => `
    <div class="dock-task ${t.status}" data-dock-task="${esc(t.id)}">
      <div class="dock-task-head">
        <span class="dock-task-name" title="${esc(t.name)}">${esc(t.name)}</span>
        <span class="dock-task-state">${taskStatusText(t)}</span>
      </div>
      <div class="progress"><i style="width:${esc(t.progress)}%"></i></div>
      <div class="dock-task-detail">${esc(t.detail || '')}</div>
      ${taskByteLine(t) ? `<div class="dock-task-meta">${esc(taskByteLine(t))}</div>` : ''}
    </div>`).join('');

  root.innerHTML = `
    <div class="dock-head" id="dock-toggle">
      <span>下载任务${running.length ? `（${running.length} 个进行中）` : ''}</span>
      <span class="dock-head-actions">
        <button class="dock-link" id="dock-open">查看全部</button>
        <button class="dock-link" id="dock-collapse">${state.dockOpen ? '收起' : '展开'}</button>
      </span>
    </div>
    <div class="dock-body ${state.dockOpen ? '' : 'hidden'}">
      ${rows}
      ${tasks.length > 3 ? `<div class="dock-more">还有 ${tasks.length - 3} 个任务…</div>` : ''}
    </div>`;
  document.getElementById('dock-toggle').onclick = (e) => {
    if (e.target.closest('button')) return;
    state.dockOpen = !state.dockOpen;
    renderTaskDock();
  };
  document.getElementById('dock-collapse').onclick = () => {
    state.dockOpen = !state.dockOpen;
    renderTaskDock();
  };
  document.getElementById('dock-open').onclick = () => switchView('tasks');
  root.querySelectorAll('[data-dock-task]').forEach((el) => {
    el.onclick = () => switchView('tasks');
  });
}

/* ---------------- 录屏（桌面全屏录制） ---------------- */
function saveRecSettings() {
  try { localStorage.setItem('mcw.recording.settings', JSON.stringify(state.recording.settings)); } catch (_) { /* 忽略 */ }
}

function fmtRecTime(sec) {
  const total = Math.max(0, Math.floor(Number(sec) || 0));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, '0');
  const ss = String(s).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function recPlatformInstallHint(platform) {
  if (platform === 'windows') return 'winget install Gyan.FFmpeg';
  if (platform === 'macos') return 'brew install ffmpeg';
  return 'sudo apt install ffmpeg';
}

function updateRecIndicator(info) {
  const el = $('#rec-indicator');
  if (!el) return;
  if (info && info.active) {
    el.textContent = `● REC ${fmtRecTime(info.elapsedSecs)}`;
    el.classList.remove('hidden');
  } else {
    el.classList.add('hidden');
  }
}

function recFileListHtml() {
  const files = state.recording.files || [];
  if (!files.length) return '<div class="muted">还没有录屏文件。</div>';
  return files.map((f) => `
    <div class="rec-item">
      <div>
        <div class="rec-item-name">${esc(f.name)}</div>
        <div class="rec-item-meta">${formatBytes(f.sizeBytes)}${f.modified ? ` · ${new Date(f.modified * 1000).toLocaleString()}` : ''}</div>
      </div>
      <button class="btn secondary btn-sm" data-rec-delete="${esc(f.path)}">删除</button>
    </div>`).join('');
}

function paintRecordDom() {
  const info = state.recording.info || {};
  const busy = state.recording.busy;
  const active = !!info.active;
  const btn = $('#btn-rec-toggle');
  if (btn) {
    btn.disabled = busy || (!active && info.ffmpeg === false);
    btn.classList.toggle('recording', active);
    btn.textContent = busy ? '处理中…' : (active ? '■ 停止录屏并保存' : '● 开始录屏');
  }
  ['rec-fps', 'rec-quality', 'rec-resolution'].forEach((id) => {
    const el = document.getElementById(id);
    if (el) el.disabled = active || busy;
  });
  const timer = $('#rec-timer');
  if (timer) timer.textContent = active ? fmtRecTime(info.elapsedSecs) : '00:00';
  const stateEl = $('#rec-state');
  if (stateEl) {
    stateEl.textContent = active
      ? `正在录屏 · ${info.fps || 30} FPS · ${info.fileName || ''}`
      : (state.recording.error ? `录屏出错：${state.recording.error}` : '当前未在录屏');
  }
  const pathEl = $('#rec-path');
  if (pathEl) pathEl.textContent = active ? (info.path || '') : (info.outputDir ? `保存目录：${info.outputDir}` : '');
  updateRecIndicator(info);
}

async function loadRecordingFiles() {
  try {
    state.recording.files = await invoke('recording_list');
  } catch (_) { state.recording.files = []; }
  const list = $('#rec-file-list');
  if (list) {
    list.innerHTML = recFileListHtml();
    list.querySelectorAll('[data-rec-delete]').forEach((b) => {
      b.onclick = async () => {
        if (!confirm('确定删除这个录屏文件？删除后无法恢复。')) return;
        try {
          await invoke('recording_delete', { path: b.dataset.recDelete });
          await loadRecordingFiles();
          toast('已删除录屏文件');
        } catch (err) { toast(String(err), 5000); }
      };
    });
  }
}

async function refreshRecordingStatus(manual = false) {
  let info;
  try {
    info = await invoke('recording_status');
  } catch (err) {
    if (manual) toast(String(err), 5000);
    return;
  }
  const wasActive = state.recording.lastActive;
  state.recording.info = info;
  state.recording.lastActive = !!info.active;
  if (info.error) {
    state.recording.error = info.error;
    if (wasActive) toast(`录屏异常结束：${info.error}`, 8000);
  } else if (info.active) {
    state.recording.error = '';
  }
  if (wasActive && !info.active && state.view === 'record') {
    loadRecordingFiles();
  }
  if (state.view === 'record') paintRecordDom();
  else updateRecIndicator(info);
}

function renderRecord(view) {
  const st = state.recording.settings;
  const info = state.recording.info || {};
  const active = !!info.active;
  view.innerHTML = `
    <div class="rec-layout">
      <section class="card rec-card">
        <div class="rec-title">全屏录屏</div>
        <div class="rec-desc">录制整个桌面（包含 Minecraft 游戏窗口）。录屏在独立进程中运行，切到其他页面或让游戏窗口置前都不会中断；停止后自动保存为 H.264 MP4。</div>
        ${info.ffmpeg === false ? `<div class="rec-warn">未检测到 <code>ffmpeg</code>，无法开始录屏。请先安装：<code>${esc(recPlatformInstallHint(info.platform || 'linux'))}</code>（Windows / macOS / Linux 命令见页面提示），安装后点击「刷新列表」或重开启动器。</div>` : ''}
        <div class="rec-settings">
          <div class="rec-field"><label for="rec-fps">帧率</label>
            <select id="rec-fps">
              <option value="30" ${st.fps === 30 ? 'selected' : ''}>30 FPS</option>
              <option value="60" ${st.fps === 60 ? 'selected' : ''}>60 FPS（更流畅）</option>
            </select>
          </div>
          <div class="rec-field"><label for="rec-quality">画质</label>
            <select id="rec-quality">
              <option value="high" ${st.quality === 'high' ? 'selected' : ''}>高（CRF 18）</option>
              <option value="medium" ${st.quality === 'medium' ? 'selected' : ''}>中（CRF 23）</option>
              <option value="low" ${st.quality === 'low' ? 'selected' : ''}>低（CRF 28，文件小）</option>
            </select>
          </div>
          <div class="rec-field"><label for="rec-resolution">分辨率</label>
            <select id="rec-resolution">
              <option value="original" ${st.resolution === 'original' ? 'selected' : ''}>原始屏幕分辨率</option>
              <option value="1080p" ${st.resolution === '1080p' ? 'selected' : ''}>1080p</option>
              <option value="720p" ${st.resolution === '720p' ? 'selected' : ''}>720p</option>
              <option value="480p" ${st.resolution === '480p' ? 'selected' : ''}>480p</option>
            </select>
          </div>
        </div>
        <button class="btn rec-main-btn ${active ? 'recording' : ''}" id="btn-rec-toggle">${active ? '■ 停止录屏并保存' : '● 开始录屏'}</button>
        <div class="rec-status-row">
          <div>
            <div id="rec-state">${active ? `正在录屏 · ${esc(info.fileName || '')}` : (state.recording.error ? `录屏出错：${esc(state.recording.error)}` : '当前未在录屏')}</div>
            <div class="rec-path" id="rec-path">${active ? esc(info.path || '') : (info.outputDir ? `保存目录：${esc(info.outputDir)}` : '')}</div>
          </div>
          <div class="rec-timer" id="rec-timer">${active ? fmtRecTime(info.elapsedSecs) : '00:00'}</div>
        </div>
        <div class="row" style="margin-top:14px;">
          <button class="btn secondary" id="btn-rec-open">打开录屏目录</button>
          <button class="btn secondary" id="btn-rec-refresh">刷新列表</button>
        </div>
        <div class="rec-path" style="margin-top:10px;">提示：首次在 macOS 录屏时，系统会要求给启动器/终端授予「屏幕录制」权限；Linux 需要 X11 或 XWayland 会话。</div>
      </section>
      <section class="card rec-card">
        <div class="rec-title" style="font-size:15px;">已保存的录屏</div>
        <div id="rec-file-list" class="rec-list">${recFileListHtml()}</div>
      </section>
    </div>`;

  const bindSetting = (id, key, parser = (v) => v) => {
    const el = document.getElementById(id);
    if (!el) return;
    el.onchange = () => {
      state.recording.settings[key] = parser(el.value);
      saveRecSettings();
    };
  };
  bindSetting('rec-fps', 'fps', (v) => Number(v));
  bindSetting('rec-quality', 'quality');
  bindSetting('rec-resolution', 'resolution');

  $('#btn-rec-toggle').onclick = async () => {
    if (state.recording.busy) return;
    state.recording.busy = true;
    paintRecordDom();
    try {
      if (state.recording.info && state.recording.info.active) {
        const res = await invoke('recording_stop');
        state.recording.error = '';
        state.recording.info = res;
        state.recording.lastActive = false;
        toast(`录屏已保存：${res.fileName || res.path}（${formatBytes(res.sizeBytes || 0)}）`, 7000);
        await loadRecordingFiles();
      } else {
        const s = state.recording.settings;
        state.recording.error = '';
        const res = await invoke('recording_start', { fps: s.fps, quality: s.quality, resolution: s.resolution });
        state.recording.info = res;
        state.recording.lastActive = true;
        toast('开始录屏，切到游戏窗口即可录制', 4000);
      }
    } catch (err) {
      state.recording.error = String(err);
      toast(String(err), 8000);
      await refreshRecordingStatus();
    } finally {
      state.recording.busy = false;
      paintRecordDom();
    }
  };
  $('#btn-rec-open').onclick = async () => {
    try { await invoke('recording_open_dir'); } catch (err) { toast(String(err), 5000); }
  };
  $('#btn-rec-refresh').onclick = async () => {
    await refreshRecordingStatus(true);
    await loadRecordingFiles();
    toast('已刷新');
  };
  paintRecordDom();
  loadRecordingFiles();
}

/* ---------------- 路由 ---------------- */
function switchView(view) {
  if (state.view === 'lan' && view !== 'lan') stopLanPolling();
  if (state.view === 'server' && view !== 'server') stopServerPolling();
  state.view = view;
  document.querySelectorAll('.nav-btn').forEach((b) => {
    b.classList.toggle('active', b.dataset.view === view);
  });
  render();
}

function render() {
  const view = $('#view');
  // 下载页固定整页高度，只让右侧条目列表滚动，左侧分类栏不跟着滚。
  view.classList.toggle('view-fixed', state.view === 'download' || state.view === 'server' || state.view === 'music');
  switch (state.view) {
    case 'play': renderPlay(view); break;
    case 'download': renderDownload(view); break;
    case 'music': renderMusic(view); break;
    case 'lan': renderLan(view); break;
    case 'record': renderRecord(view); break;
    case 'server': renderServer(view); break;
    case 'settings': renderSettings(view); break;
    case 'optimize': renderOptimize(view); break;
    case 'java': renderJava(view); break;
    case 'ai': renderAi(view); break;
    case 'tasks': renderTasks(view); break;
  }
  renderTaskDock();
  renderMusicMini();
}

/* ---------------- 启动页 ---------------- */

function loadLastPlayed() {
  try {
    const raw = localStorage.getItem('mcw.lastPlayed');
    const map = raw ? JSON.parse(raw) : {};
    return map && typeof map === 'object' ? map : {};
  } catch (_) {
    return {};
  }
}

function markInstancePlayed(id) {
  if (!id) return;
  state.lastPlayed[id] = Date.now();
  try { localStorage.setItem('mcw.lastPlayed', JSON.stringify(state.lastPlayed)); } catch (_) { /* 隐私模式忽略 */ }
}

function parseInstanceTimestamp(value) {
  const s = String(value || '').trim();
  if (!s) return 0;
  if (/^\d+$/.test(s)) {
    const n = Number(s);
    return s.length <= 10 ? n * 1000 : n;
  }
  return Date.parse(s) || 0;
}

function instanceSortTime(v) {
  const played = Number(state.lastPlayed[v.id] || 0);
  // 老版本把 installed_at 存成 Unix 秒字符串；同时兼容 ISO 时间，避免新装实例排序时被当成 0。
  const installed = parseInstanceTimestamp(v.installed_at);
  return Math.max(played, installed);
}

function quickPlayKindLabel(kind) {
  return { singleplayer: '单人存档', multiplayer: '多人服务器', realms: 'Realms' }[kind] || '';
}

// 只认真实的 MC 版本号；外部实例的 mc_version 有时会被写成实例 ID，
// 例如 1.20.1-Forge，这种值不能带进搜索或版本筛选。
function isValidMcVersion(value) {
  const v = String(value || '').trim();
  return /^\d+\.\d+(\.\d+)?(-(pre|rc)\d+)?$/i.test(v) || /^\d{2}w\d{2}[a-z]$/i.test(v);
}

function compareMcVersion(a, b) {
  const pa = String(a || '').split(/[.\-+]/).map((x) => parseInt(x, 10) || 0);
  const pb = String(b || '').split(/[.\-+]/).map((x) => parseInt(x, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const d = (pa[i] || 0) - (pb[i] || 0);
    if (d) return d;
  }
  return 0;
}

function filteredInstances() {
  const q = String(state.instanceQuery || '').trim().toLowerCase();
  let list = (state.localVersions || []).slice();
  if (q) {
    list = list.filter((v) => [v.name, v.mc_version, v.loader, v.loader_version, v.source]
      .filter(Boolean).join(' ').toLowerCase().includes(q));
  }
  list.sort((a, b) => {
    if (state.instanceSort === 'name') return String(a.name || '').localeCompare(String(b.name || ''), 'zh-Hans-CN');
    if (state.instanceSort === 'version') {
      const d = compareMcVersion(b.mc_version, a.mc_version);
      return d || String(a.name || '').localeCompare(String(b.name || ''), 'zh-Hans-CN');
    }
    return instanceSortTime(b) - instanceSortTime(a);
  });
  return list;
}

function instanceRowHtml(v) {
  const hasQuickPlay = !!(v.quick_play_kind && v.quick_play_target);
  return `
      <div class="instance-item ${state.selectedInstance === v.id ? 'selected' : ''}" data-id="${esc(v.id)}" title="双击启动 · 右键打开更多操作">
        <span class="check"></span>
        <div class="instance-item-info">
          <div class="instance-name">${esc(v.name)}${v.external ? `<span class="badge-ext">外部 · ${esc(v.source || '其他启动器')}</span>` : ''}${hasQuickPlay ? '<span class="badge-quick">快速进入</span>' : ''}</div>
          <div class="muted">${esc(v.mc_version)} · ${esc(v.loader)}${v.loader_version ? ' ' + esc(v.loader_version) : ''}</div>
        </div>
        <div class="instance-row-actions">
          <button type="button" class="inst-row-btn" data-inst-settings="${esc(v.id)}" title="实例设置" aria-label="实例设置">⚙</button>
          <button type="button" class="inst-row-btn" data-inst-more="${esc(v.id)}" title="更多操作" aria-label="更多操作">⋯</button>
        </div>
      </div>`;
}

function instanceRowsHtml(list) {
  return list.map(instanceRowHtml).join('');
}

/**
 * 大列表窗口化渲染：只挂载可视区附近的行，避免几百个实例/内容条目一次性
 * 创建大量 DOM。低于阈值时保持原来的全量渲染，避免小列表出现定位差异。
 */
function renderVirtualList(container, items, options) {
  const rowHeight = options.rowHeight || 66;
  const threshold = options.threshold || 80;
  const emptyHtml = options.emptyHtml || '';
  container.onscroll = null;
  container.classList.remove('virtual-list');
  if (!items.length || items.length <= threshold) {
    container.innerHTML = items.length ? items.map(options.render).join('') : emptyHtml;
    if (options.afterRender) options.afterRender(container);
    return;
  }
  container.classList.add('virtual-list');
  container.innerHTML = `
    <div class="virtual-spacer" style="height:${items.length * rowHeight}px"></div>
    <div class="virtual-window"></div>`;
  const windowEl = container.querySelector('.virtual-window');
  let frame = 0;
  const paint = () => {
    const top = container.scrollTop;
    const height = container.clientHeight || 480;
    const start = Math.max(0, Math.floor(top / rowHeight) - 3);
    const end = Math.min(items.length, Math.ceil((top + height) / rowHeight) + 3);
    windowEl.style.transform = `translateY(${start * rowHeight}px)`;
    windowEl.innerHTML = items.slice(start, end).map((item) => `
      <div class="virtual-row" style="height:${rowHeight - 8}px;">${options.render(item)}</div>`).join('');
    if (options.afterRender) options.afterRender(windowEl);
  };
  container.onscroll = () => {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      paint();
    });
  };
  paint();
}

function instanceActionbarHtml(selected) {
  if (!selected) {
    return '<div class="instance-actionbar muted" id="instance-actionbar">选择一个实例后可直接启动。</div>';
  }
  return `
    <div class="instance-actionbar" id="instance-actionbar">
      <div class="instance-current">
        <div class="instance-name">${esc(selected.name)}</div>
        <div class="muted">MC ${esc(selected.mc_version)} · ${esc(selected.loader)}${selected.loader_version ? ' ' + esc(selected.loader_version) : ''}${selected.quick_play_kind && selected.quick_play_target ? ` · 启动后进入：${esc(selected.quick_play_target)}` : ''}</div>
      </div>
      <div class="instance-actions">
        <button class="btn btn-launch-main" id="btn-launch-main">▶ 启动游戏</button>
        <button class="btn secondary" id="btn-open-dir-main" title="在文件管理器中打开 mods / saves / logs 所在目录">📂 打开目录</button>
        <button class="btn secondary" id="btn-content-mgr-main">管理内容</button>
        <button class="btn secondary" id="btn-instance-set-main">实例设置</button>
        <button class="btn secondary" id="btn-instance-more-main" title="重命名、复制、删除、清理日志、导出整合包…">更多 ▾</button>
      </div>
    </div>`;
}

function bindMainInstanceActions(view) {
  const mainContent = $('#btn-content-mgr-main');
  if (mainContent) mainContent.onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openContentManager(state.selectedInstance);
  };
  const mainSettings = $('#btn-instance-set-main');
  if (mainSettings) mainSettings.onclick = () => openInstanceSettings();
  const mainLaunch = $('#btn-launch-main');
  if (mainLaunch) mainLaunch.onclick = launchSelected;
  const mainOpen = $('#btn-open-dir-main');
  if (mainOpen) mainOpen.onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openInstanceFolder(state.selectedInstance);
  };
  const mainMore = $('#btn-instance-more-main');
  if (mainMore) mainMore.onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openInstanceMenu(state.selectedInstance, mainMore);
  };
}

// 只更新选中态，不重建整个启动页。
// 这样滚动到列表下方再点实例时，列表不会跳回顶部，也不会闪一下。
function paintInstanceSelection(view) {
  const selected = state.localVersions.find((v) => v.id === state.selectedInstance) || null;
  view.querySelectorAll('.instance-item[data-id]').forEach((el) => {
    el.classList.toggle('selected', el.dataset.id === state.selectedInstance);
  });
  const bar = document.getElementById('instance-actionbar');
  if (bar) bar.outerHTML = instanceActionbarHtml(selected);
  bindMainInstanceActions(view);
  const detail = document.getElementById('instance-detail-body');
  if (detail) detail.innerHTML = instanceDetailHtml();
}

function selectInstance(id, view) {
  const changed = state.selectedInstance !== id;
  state.selectedInstance = id;
  // 切换实例时收起上一个实例的启动结果，避免把“未找到 Java”之类的
  // 旧错误留在新实例下面，让用户误以为新实例也启动失败。
  if (changed) state.launchProgress = { active: false, pct: 0, text: '' };
  paintInstanceSelection(view);
}

function bindInstanceRows(root, view) {
  root.querySelectorAll('.instance-item[data-id]').forEach((el) => {
    // 单击立即选中，不再延迟 300ms；双击仍能在同一个节点上触发。
    el.addEventListener('click', () => selectInstance(el.dataset.id, view));
    el.addEventListener('dblclick', () => {
      selectInstance(el.dataset.id, view);
      launchSelected();
    });
    // HMCL 同款：实例行右键直接弹出全部实例操作。
    el.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      selectInstance(el.dataset.id, view);
      openInstanceMenu(el.dataset.id, { x: e.clientX, y: e.clientY });
    });
    const bindRowButton = (btn, fn) => {
      if (!btn) return;
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        fn();
      });
      btn.addEventListener('dblclick', (e) => e.stopPropagation());
    };
    bindRowButton(el.querySelector('[data-inst-settings]'), () => {
      selectInstance(el.dataset.id, view);
      openInstanceSettings(el.dataset.id);
    });
    bindRowButton(el.querySelector('[data-inst-more]'), () => {
      selectInstance(el.dataset.id, view);
      openInstanceMenu(el.dataset.id, el.querySelector('[data-inst-more]'));
    });
  });
}

function renderInstanceList(view) {
  const list = document.getElementById('instance-list');
  if (!list) return;
  const rows = filteredInstances();
  renderVirtualList(list, rows, {
    rowHeight: 66,
    threshold: 80,
    render: instanceRowHtml,
    emptyHtml: `<div class="muted">${state.instanceQuery ? `没有匹配「${esc(state.instanceQuery)}」的实例。` : '暂无已安装版本，请到下载页下载。'}</div>`,
    afterRender: (root) => bindInstanceRows(root, view),
  });
}

function renderPlay(view) {
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  const selected = state.localVersions.find((v) => v.id === state.selectedInstance);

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
        <button class="btn secondary" id="btn-diag-log" title="启动没反应时点这里，把内容截图或复制给开发者">启动诊断</button>

        <div class="detail-box">
          <div class="detail-title">实例详情</div>
          <div id="instance-detail-body">${instanceDetailHtml()}</div>
          <div class="row" style="margin-top:8px;">
            <button class="btn secondary btn-sm" id="btn-content-mgr">管理内容</button>
            <button class="btn secondary btn-sm" id="btn-log-mgr">查看日志</button>
          </div>
        </div>

        <button class="btn secondary" id="btn-instance-mgr">实例管理</button>
        <button class="btn secondary" id="btn-instance-set">实例设置</button>
        <button class="btn secondary" id="btn-export-modpack">导出整合包</button>
        <button class="btn secondary" id="btn-local-modpack">安装本地整合包</button>
        <button class="btn secondary" id="btn-url-modpack">从网址安装整合包</button>
      </aside>

      <section class="canvas-col card">
        <div class="canvas-head">
          <div>
            <div class="detail-title">本机已安装版本</div>
            <div class="dim">单击选择，双击直接启动。</div>
          </div>
          <div class="instance-tools">
            <input type="text" id="instance-search" placeholder="搜索实例…" value="${esc(state.instanceQuery)}" autocomplete="off" />
            <select id="instance-sort" title="实例排序">
              <option value="recent" ${state.instanceSort === 'recent' ? 'selected' : ''}>最近使用</option>
              <option value="name" ${state.instanceSort === 'name' ? 'selected' : ''}>名称</option>
              <option value="version" ${state.instanceSort === 'version' ? 'selected' : ''}>游戏版本</option>
            </select>
          </div>
        </div>

        ${instanceActionbarHtml(selected)}

        <div class="launch-progress ${state.launchProgress.active ? '' : 'hidden'}" id="launch-progress">
          <div class="task-head"><span>启动进度</span><span id="launch-progress-pct">${esc(state.launchProgress.pct)}%</span></div>
          <div class="progress"><i id="launch-progress-bar" style="width:${esc(state.launchProgress.pct)}%"></i></div>
          <div class="task-detail" id="launch-progress-text">${esc(state.launchProgress.text || '准备启动…')}</div>
        </div>

        <div class="instance-list" id="instance-list" style="margin-top:12px;"></div>
      </section>
    </div>`;

  renderInstanceList(view);

  // 事件绑定
  const search = $('#instance-search');
  if (search) {
    search.oninput = () => {
      state.instanceQuery = search.value;
      const visible = filteredInstances();
      // 当前选中的实例被搜索条件过滤掉时，同步收起操作条和详情，
      // 避免出现“列表里没有它，却能对着它点启动”的错位。
      if (state.selectedInstance && !visible.some((v) => v.id === state.selectedInstance)) {
        state.selectedInstance = null;
        state.launchProgress = { active: false, pct: 0, text: '' };
        paintInstanceSelection(view);
      }
      renderInstanceList(view);
    };
  }
  const sort = $('#instance-sort');
  if (sort) {
    sort.onchange = () => {
      state.instanceSort = sort.value;
      renderInstanceList(view);
    };
  }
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
  $('#btn-export-log').onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openContentManager(state.selectedInstance, 'log');
  };
  $('#btn-diag-log').onclick = () => openDiagLogViewer();
  hydrateAvatars(view);
  $('#btn-instance-mgr').onclick = openInstanceManager;
  $('#btn-instance-set').onclick = () => openInstanceSettings();
  $('#btn-export-modpack').onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openExportModpackDialog(state.selectedInstance);
  };
  $('#btn-local-modpack').onclick = installLocalModpackDialog;
  $('#btn-url-modpack').onclick = openUrlModpackDialog;
  $('#btn-content-mgr').onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openContentManager(state.selectedInstance);
  };
  $('#btn-log-mgr').onclick = () => {
    if (!state.selectedInstance) { toast('请先选择实例'); return; }
    openContentManager(state.selectedInstance, 'log');
  };
  bindMainInstanceActions(view);
}

function instanceDetailHtml() {
  const v = state.localVersions.find((x) => x.id === state.selectedInstance);
  if (!v) return `<div class="dim">未选择实例</div>`;
  return `
    <div>模组加载器：${esc(v.loader)}</div>
    <div>加载器版本：${esc(v.loader_version || '—')}</div>
    <div>游戏版本：MC ${esc(v.mc_version)}</div>
    <div>版本隔离：${v.external ? '外部目录（原地读取）' : '独立游戏目录'}</div>
    <div>Java：${esc(v.java || '自动检测')}</div>
    <div>快速进入：${v.quick_play_kind && v.quick_play_target ? `${esc(quickPlayKindLabel(v.quick_play_kind))} · ${esc(v.quick_play_target)}` : '未设置'}</div>`;
}

/* ---------------- HMCL 风格实例便捷操作：行内按钮 / 右键菜单 / 重命名复制删除 ---------------- */
let instanceMenuCleanup = null;

function closeInstanceMenu() {
  document.querySelectorAll('.instance-menu').forEach((m) => m.remove());
  if (instanceMenuCleanup) {
    const fn = instanceMenuCleanup;
    instanceMenuCleanup = null;
    fn();
  }
}

/** 重新拉取本地实例列表，并尽量保留 / 切换到 preferredId。 */
async function refreshInstancesLocal(preferredId = null) {
  const previous = state.selectedInstance;
  state.localVersions = await call('list_local_versions');
  const has = (id) => !!id && state.localVersions.some((v) => v.id === id);
  if (has(preferredId)) state.selectedInstance = preferredId;
  else if (has(previous)) state.selectedInstance = previous;
  else state.selectedInstance = state.localVersions[0] ? state.localVersions[0].id : null;
  if (state.selectedInstance === null && state.localVersions.length) {
    state.selectedInstance = state.localVersions[0].id;
  }
}

function suggestCopyInstanceName(instance) {
  const base = String(instance.id || instance.name || 'Instance')
    .replace(/[^A-Za-z0-9._+\-()!& ]/g, '')
    .trim()
    .replace(/^[^A-Za-z0-9]+/, '')
    .replace(/[^A-Za-z0-9]+$/, '')
    .slice(0, 48) || 'Instance';
  for (let i = 1; i <= 99; i += 1) {
    const candidate = i === 1 ? `${base}-Copy` : `${base}-Copy-${i}`;
    if (instanceNameError(candidate)) continue;
    if (!(state.localVersions || []).some((v) => v.id === candidate)) return candidate;
  }
  return `Copy-${Date.now().toString(36)}`;
}

async function openInstanceFolder(instanceId) {
  try {
    await call('open_instance_dir', { instanceId });
  } catch (_) { /* call 已提示 */ }
}

async function cleanInstanceLogs(instanceId) {
  try {
    const r = await call('clean_instance_logs', { instanceId });
    if (!r || !r.removedFiles) {
      toast('没有需要清理的日志或崩溃报告');
    } else {
      toast(`已清理 ${r.removedFiles} 个日志文件，释放 ${formatBytes(r.freedBytes || 0)}`);
    }
  } catch (_) { /* call 已提示 */ }
}

/**
 * 实例「更多」菜单（HMCL 的实例菜单）：支持传入按钮元素定位，
 * 或传 {x, y} 作为右键菜单在光标处弹出。
 */
function openInstanceMenu(instanceId, anchor, opts = {}) {
  closeInstanceMenu();
  const v = (state.localVersions || []).find((x) => x.id === instanceId);
  if (!v) { toast('实例不存在，可能已被删除'); return; }
  const fromManager = !!opts.fromManager;
  const canMoveFolder = !v.external && v.id === v.name;
  const menu = document.createElement('div');
  menu.className = 'instance-menu';
  menu.setAttribute('role', 'menu');
  const item = (action, icon, label, extra = {}) => {
    const disabled = !!extra.disabled;
    return `<button type="button" class="instance-menu-item${extra.danger ? ' danger' : ''}" data-inst-act="${action}"${disabled ? ' disabled' : ''}${extra.title ? ` title="${esc(extra.title)}"` : ''}>
      <span class="instance-menu-icon">${icon}</span><span>${esc(label)}</span>
    </button>`;
  };
  menu.innerHTML = `
    ${item('launch', '▶', '启动游戏')}
    ${item('settings', '⚙', '实例设置')}
    ${item('content', '🧩', '管理内容（模组 / 资源包 / 光影）')}
    ${item('maps', '🗺', '地图管理')}
    <div class="instance-menu-sep"></div>
    ${item('open', '📂', '打开实例文件夹')}
    ${item('rename', '✏', `重命名${canMoveFolder ? '实例' : '显示名称'}…`)}
    ${item('duplicate', '⧉', '复制实例…', { disabled: v.external, title: v.external ? '外部登记的实例请在「实例管理 → 其他启动器游戏」中用「复制导入」' : '复制 mods、配置与设置，可选择是否带上存档' })}
    ${v.external ? '' : item('clean', '🧹', '清理日志与崩溃报告')}
    ${item('export', '📦', '导出整合包')}
    <div class="instance-menu-sep"></div>
    ${item('delete', '🗑', v.external ? '移除实例登记…' : '删除实例…', { danger: true })}
  `;
  document.body.appendChild(menu);

  const rect = anchor && typeof anchor.getBoundingClientRect === 'function' ? anchor.getBoundingClientRect() : null;
  const pointX = anchor && typeof anchor.x === 'number' ? anchor.x : (rect ? rect.right : 24);
  const pointY = anchor && typeof anchor.y === 'number' ? anchor.y : (rect ? rect.bottom : 24);
  const mw = menu.offsetWidth || 270;
  const mh = menu.offsetHeight || 360;
  let left = Math.max(8, Math.min(pointX, window.innerWidth - mw - 8));
  if (rect && anchor && typeof anchor.getBoundingClientRect === 'function') {
    // 点击「更多」按钮时右对齐到按钮右侧，避免菜单跑出窗口。
    left = Math.max(8, Math.min(rect.right - mw, window.innerWidth - mw - 8));
  }
  let top = pointY + 4;
  if (top + mh > window.innerHeight - 8) top = Math.max(8, pointY - mh - 4);
  menu.style.left = `${left}px`;
  menu.style.top = `${top}px`;

  menu.querySelectorAll('[data-inst-act]').forEach((btn) => {
    btn.onclick = async (e) => {
      e.stopPropagation();
      if (btn.disabled) return;
      const act = btn.dataset.instAct;
      closeInstanceMenu();
      await runInstanceAction(act, instanceId, { fromManager });
    };
  });

  // 等当前这次点击事件派发完再挂“点击外部关闭”，否则菜单会刚打开就关掉。
  setTimeout(() => {
    if (!document.body.contains(menu)) return;
    const onDocDown = (e) => { if (!menu.contains(e.target)) closeInstanceMenu(); };
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        closeInstanceMenu();
      }
    };
    const onClose = () => closeInstanceMenu();
    document.addEventListener('mousedown', onDocDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('blur', onClose);
    window.addEventListener('resize', onClose);
    instanceMenuCleanup = () => {
      document.removeEventListener('mousedown', onDocDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('blur', onClose);
      window.removeEventListener('resize', onClose);
    };
  }, 0);
}

async function runInstanceAction(action, instanceId, ctx = {}) {
  const v = (state.localVersions || []).find((x) => x.id === instanceId);
  if (!v) { toast('实例不存在'); return; }
  const fromManager = !!ctx.fromManager;
  const finishChange = async (preferredId, info = {}) => {
    await refreshInstancesLocal(preferredId);
    if (info.renamed && info.oldId && info.oldId !== preferredId && state.lastPlayed[info.oldId] != null) {
      state.lastPlayed[preferredId] = state.lastPlayed[info.oldId];
      delete state.lastPlayed[info.oldId];
      try { localStorage.setItem('mcw.lastPlayed', JSON.stringify(state.lastPlayed)); } catch (_) { /* 忽略 */ }
    }
    closeModal();
    render();
    if (fromManager) await openInstanceManager();
  };

  if (action === 'launch') {
    closeModal();
    state.selectedInstance = instanceId;
    if (state.view !== 'play') switchView('play');
    else {
      const view = $('#view');
      if (view) paintInstanceSelection(view);
    }
    launchSelected();
    return;
  }
  if (action === 'settings') { openInstanceSettings(instanceId); return; }
  if (action === 'content') { openContentManager(instanceId); return; }
  if (action === 'maps') { openMapManager(instanceId); return; }
  if (action === 'open') { await openInstanceFolder(instanceId); return; }
  if (action === 'clean') { await cleanInstanceLogs(instanceId); return; }
  if (action === 'export') { openExportModpackDialog(instanceId); return; }
  if (action === 'rename') {
    openInstanceNameDialog({
      mode: 'rename',
      instance: v,
      onDone: (updated) => finishChange(updated.id, { renamed: true, oldId: instanceId }),
    });
    return;
  }
  if (action === 'duplicate') {
    openInstanceNameDialog({
      mode: 'duplicate',
      instance: v,
      onDone: (created) => finishChange(created.id),
    });
    return;
  }
  if (action === 'delete') {
    const external = !!v.external;
    const message = external
      ? `「${v.name}」是从其他启动器原地登记的外部实例。\n\n这里只会移除本启动器里的登记信息，不会修改或删除原启动器的游戏目录与存档，可以随时重新扫描导入。`
      : `将把实例「${v.name}」整个移动到启动器回收站（启动器数据目录下的 trash/ 文件夹）。\n\n包含 mods、配置、资源包、光影与全部存档；之后可以在回收站里手动找回。`;
    const confirmed = await askConfirm(external ? '移除外部实例登记' : '删除实例', message, external ? '移除登记' : '删除');
    if (!confirmed) return;
    try {
      const res = await call('delete_instance', { instanceId });
      toast(res && res.external ? '已移除实例登记，原启动器文件未改动' : `已删除实例「${v.name}」，已移到启动器回收站`, 4200);
    } catch (_) {
      return;
    }
    await finishChange(null, { deleted: true });
  }
}

/** 重命名 / 复制实例共用的名称输入弹窗（保留底层实例管理弹窗）。 */
function openInstanceNameDialog({ mode, instance, onDone }) {
  const isRename = mode === 'rename';
  const initial = isRename ? String(instance.name || '') : suggestCopyInstanceName(instance);
  const canMoveFolder = isRename && !instance.external && instance.id === instance.name;
  const defaultHint = isRename
    ? (canMoveFolder
      ? '可包含英文、数字和常见特殊符号，开头和结尾必须是英文字母或数字；重命名会同时修改实例文件夹。'
      : (instance.external
        ? '外部实例只修改启动器内的显示名称，不改原启动器目录；新名称需满足英文命名规则。'
        : '该实例目录带固定后缀，只修改启动器内的显示名称；新名称需满足英文命名规则。'))
    : '会复制 mods、配置、资源包、光影和实例设置；日志与崩溃报告不复制。';
  const mask = document.createElement('div');
  mask.className = 'modal-mask instance-name-modal';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(560px,94vw);">
      <div class="modal-title">${isRename ? `重命名实例 · ${esc(instance.name)}` : `复制实例 · ${esc(instance.name)}`}</div>
      <div class="modal-body">
        <div class="field">
          <label>${isRename ? '新实例名称' : '新实例名称'}</label>
          <input type="text" id="inst-name-input" maxlength="64" value="${esc(initial)}" autocomplete="off" spellcheck="false" />
          <div class="dim" id="inst-name-hint">${esc(defaultHint)}</div>
        </div>
        ${isRename ? '' : `
          <div class="field">
            <label class="check-row">
              <input type="checkbox" id="inst-copy-saves" />
              <span>同时复制存档 saves（默认不复制，避免一份世界出现两个副本）</span>
            </label>
            <div class="dim">不勾选时新实例保留独立设置和全部 mods，但存档为空；两个实例之后互不影响。</div>
          </div>`}
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="inst-name-cancel">取消</button>
        <button class="btn" id="inst-name-ok">${isRename ? '重命名' : '复制'}</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const input = mask.querySelector('#inst-name-input');
  const hint = mask.querySelector('#inst-name-hint');
  const okBtn = mask.querySelector('#inst-name-ok');
  const cancelBtn = mask.querySelector('#inst-name-cancel');
  let busy = false;
  const showError = (msg) => {
    hint.textContent = msg || defaultHint;
    hint.style.color = msg ? '#ff8d8d' : '';
  };
  const refresh = () => {
    const err = instanceNameError(input.value);
    showError(err);
    okBtn.disabled = busy || !!err;
    return err;
  };
  const cleanup = () => {
    document.removeEventListener('keydown', onKey, true);
    mask.remove();
  };
  const submit = async () => {
    if (busy) return;
    const err = refresh();
    if (err) { input.focus(); return; }
    const name = input.value.trim();
    busy = true;
    refresh();
    okBtn.textContent = isRename ? '重命名中…' : '复制中…';
    try {
      let result;
      if (isRename) {
        result = await invoke('rename_instance', { instanceId: instance.id, newName: name });
      } else {
        const copySaves = !!mask.querySelector('#inst-copy-saves')?.checked;
        result = await invoke('duplicate_instance', { instanceId: instance.id, newName: name, copySaves });
      }
      busy = false;
      cleanup();
      toast(isRename ? `已重命名为「${result.name}」` : `已复制为实例「${result.name}」`);
      await onDone(result);
    } catch (e) {
      busy = false;
      okBtn.textContent = isRename ? '重命名' : '复制';
      const msg = typeof e === 'string' ? e : ((e && e.message) || '操作失败');
      showError(msg);
      okBtn.disabled = false;
      input.focus();
    }
  };
  const onKey = (e) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      cleanup();
    } else if (e.key === 'Enter' && document.activeElement === input) {
      e.preventDefault();
      submit();
    }
  };
  input.addEventListener('input', refresh);
  cancelBtn.onclick = cleanup;
  okBtn.onclick = submit;
  mask.addEventListener('click', (e) => { if (e.target === mask) cleanup(); });
  document.addEventListener('keydown', onKey, true);
  refresh();
  setTimeout(() => { input.focus(); input.select(); }, 0);
}

/* ---------------- 实例管理（读取其他启动器游戏） ---------------- */
async function openInstanceManager() {
  if (document.getElementById('modal-mask')) closeModal();
  let games = [];
  try {
    games = await call('list_local_versions');
    if (!state.config) state.config = await call('get_config');
  } catch (_) { return; }

  const rows = games.map((v) => `
    <div class="mgr-row">
      <div class="mgr-info">
        <div class="instance-name">${esc(v.name)}${v.external ? `<span class="badge-ext">外部 · ${esc(v.source || '其他启动器')}</span>` : ''}${v.quick_play_kind && v.quick_play_target ? '<span class="badge-quick">快速进入</span>' : ''}</div>
        <div class="muted">${esc(v.mc_version)} · ${esc(v.loader)}${v.loader_version ? ' ' + esc(v.loader_version) : ''} · ${v.external ? '外部目录' : '独立游戏目录'}</div>
      </div>
      <div class="mgr-actions">
        <button class="btn secondary btn-sm" type="button" data-manage="${esc(v.id)}">管理内容</button>
        <button class="btn secondary btn-sm" type="button" data-settings="${esc(v.id)}">实例设置</button>
        <button class="btn secondary btn-sm" type="button" data-more="${esc(v.id)}" title="重命名、复制、删除、打开文件夹、清理日志、导出整合包…">更多 ▾</button>
      </div>
    </div>`).join('');

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(780px,94vw);max-height:86vh;overflow:auto;">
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
          <div class="row" style="margin-bottom:8px;flex-wrap:wrap;">
            <button class="btn secondary" id="btn-scan-others">扫描其他启动器</button>
            <button class="btn" id="mgr-local-modpack" style="width:auto;">安装本地整合包</button>
            <button class="btn secondary" id="mgr-url-modpack" style="width:auto;">从网址安装整合包</button>
          </div>
          <div id="scan-results" class="mgr-list" style="margin-top:10px;"></div>
        </div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="mgr-close">关闭</button></div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  mask.querySelector('#mgr-close').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  mask.querySelectorAll('[data-manage]').forEach((btn) => {
    btn.onclick = () => openContentManager(btn.dataset.manage);
  });
  mask.querySelectorAll('[data-settings]').forEach((btn) => {
    btn.onclick = () => openInstanceSettings(btn.dataset.settings);
  });
  mask.querySelectorAll('[data-more]').forEach((btn) => {
    btn.onclick = (e) => {
      e.stopPropagation();
      openInstanceMenu(btn.dataset.more, btn, { fromManager: true });
    };
  });
  mask.querySelector('#mgr-local-modpack').onclick = () => {
    closeModal();
    installLocalModpackDialog();
  };
  mask.querySelector('#mgr-url-modpack').onclick = () => {
    closeModal();
    openUrlModpackDialog();
  };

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


/* ---------------- 实例内容管理（模组 / 资源包 / 光影 / 存档） ---------------- */
async function openContentManager(instanceId, initialKind = 'mod') {
  const inst = state.localVersions.find((v) => v.id === instanceId);
  if (!inst) { toast('找不到实例'); return; }
  // 从实例管理弹窗进入时，先关掉旧弹窗，避免两层遮罩叠在一起。
  if (document.getElementById('modal-mask')) closeModal();
  let kind = initialKind;
  const tabs = [
    ['mod', '模组'], ['resourcepack', '资源包'], ['shader', '光影'],
    ['world', '存档'], ['log', '日志'], ['crash', '崩溃报告'],
  ];
  const isLog = () => kind === 'log' || kind === 'crash';
  const importExts = () => kind === 'mod' ? ['jar'] : (kind === 'resourcepack' || kind === 'shader') ? ['zip'] : [];
  const importable = () => importExts().length > 0;
  const selected = new Set();
  // 已检查到的更新：key = kind:name，切换分类后仍保留。
  const updates = new Map();

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.dataset.contentInstance = instanceId;
  mask.dataset.contentKind = kind;
  mask.innerHTML = `
    <div class="modal-card content-card" style="width:min(860px,94vw);max-height:88vh;overflow:hidden;display:flex;flex-direction:column;">
      <div class="modal-title">管理内容 · ${esc(inst.name)}</div>
      <div class="modal-body" style="flex:1;min-height:0;display:flex;flex-direction:column;">
        <div class="row" style="flex-wrap:wrap;">
          ${tabs.map(([k, label]) => `<button class="btn secondary btn-sm" data-kind="${k}">${label}</button>`).join('')}
          <button class="btn secondary btn-sm" id="content-diagnose" style="margin-left:auto;">诊断最近日志</button>
          <button class="btn secondary btn-sm" id="content-open-dir">打开文件夹</button>
          <button class="btn secondary btn-sm hidden" id="content-map-manager">地图管理</button>
        </div>
        <div class="content-tools">
          <button class="btn secondary btn-sm" id="content-import">导入文件</button>
          <button class="btn secondary btn-sm" id="content-check-updates">检查更新</button>
          <span class="dim" id="content-drop-tip">可拖拽 .jar 到这里；多选后支持批量操作</span>
          <span class="spacer"></span>
          <button class="btn secondary btn-sm" id="content-select-all">全选</button>
          <button class="btn secondary btn-sm" id="content-batch-enable">批量启用</button>
          <button class="btn secondary btn-sm" id="content-batch-disable">批量禁用</button>
          <button class="btn secondary btn-sm" id="content-batch-delete">批量删除</button>
          <span class="dim" id="content-sel-count"></span>
        </div>
        <div class="content-update-bar hidden" id="content-update-bar">
          <span class="dim" id="content-update-count"></span>
          <span class="spacer"></span>
          <button class="btn secondary btn-sm" id="content-select-updates">全选可更新</button>
          <button class="btn secondary btn-sm" id="content-update-selected">更新选中</button>
          <button class="btn btn-sm" id="content-update-all">一键更新全部</button>
        </div>
        <div class="dim path-line" id="content-path" title="">正在解析实例目录…</div>
        <div class="dim" id="content-summary" style="margin-bottom:8px;">正在读取…</div>
        <div class="entry-list" id="content-list" style="overflow:auto;flex:1;min-height:120px;"></div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="content-mgr-close">关闭</button></div>
      <div class="content-drop-hint hidden" id="content-drop-hint">松开鼠标以导入文件</div>
    </div>`;
  document.body.appendChild(mask);
  mask.addEventListener('mcw-content-updated', (e) => {
    const d = e.detail || {};
    updates.delete(`${d.kind}:${d.name}`);
    if (document.getElementById('content-list')) load();
  });

  const list = mask.querySelector('#content-list');
  const summary = mask.querySelector('#content-summary');
  const importBtn = mask.querySelector('#content-import');
  const checkUpdatesBtn = mask.querySelector('#content-check-updates');
  const dropTip = mask.querySelector('#content-drop-tip');
  const selectAllBtn = mask.querySelector('#content-select-all');
  const batchEnable = mask.querySelector('#content-batch-enable');
  const batchDisable = mask.querySelector('#content-batch-disable');
  const batchDelete = mask.querySelector('#content-batch-delete');
  const selCount = mask.querySelector('#content-sel-count');
  const updateBar = mask.querySelector('#content-update-bar');
  const updateCount = mask.querySelector('#content-update-count');
  const selectUpdatesBtn = mask.querySelector('#content-select-updates');
  const updateSelectedBtn = mask.querySelector('#content-update-selected');
  const updateAllBtn = mask.querySelector('#content-update-all');
  const dropHint = mask.querySelector('#content-drop-hint');
  let batchBusy = false;
  let updateBusy = false;
  let currentItems = [];

  const updatesForKind = () => [...updates.values()].filter((u) => u.kind === kind);
  const updateNameSet = () => new Set(updatesForKind().map((u) => u.name));
  const selectedUpdates = () => {
    const names = updateNameSet();
    return [...selected]
      .filter((name) => names.has(name))
      .map((name) => updates.get(`${kind}:${name}`))
      .filter(Boolean);
  };
  const enqueueContentUpdate = (info) => {
    enqueueTask(`更新${contentKindLabel(info.kind)} ${info.name}`, 'content', '正在下载新版本…', {
      type: 'content_update',
      instanceId,
      kind: info.kind,
      projectId: info.projectId,
      versionId: info.latestVersionId,
      source: info.source,
      oldName: info.name,
      latestName: info.latestName,
    });
  };
  const updateHint = (info) => {
    const parts = [`${info.currentName || info.currentVersionId} → ${info.latestName}`];
    if (info.latestDate) parts.push(info.latestDate.slice(0, 10));
    if (info.latestReleaseType) parts.push(info.latestReleaseType);
    return parts.join(' · ');
  };

  const showContentNotes = async (info) => {
    const overlay = document.createElement('div');
    overlay.id = 'content-notes-mask';
    overlay.className = 'modal-mask';
    overlay.innerHTML = `
      <div class="modal-card update-card" style="width:min(620px,94vw);">
        <div class="modal-title">${esc(info.name)} · 更新说明</div>
        <div class="modal-body">
          <div class="update-meta">
            <span>当前：${esc(info.currentName || info.currentVersionId)}</span>
            <span>新版本：${esc(info.latestName)}</span>
            ${info.latestDate ? `<span>发布时间：${esc(info.latestDate.slice(0, 10))}</span>` : ''}
          </div>
          <div class="update-notes" id="content-notes-body">正在读取更新说明…</div>
        </div>
        <div class="modal-actions"><button class="btn secondary" id="content-notes-close">关闭</button></div>
      </div>`;
    document.body.appendChild(overlay);
    const close = () => overlay.remove();
    overlay.querySelector('#content-notes-close').onclick = close;
    overlay.addEventListener('click', (e) => { if (e.target === overlay) close(); });
    const body = overlay.querySelector('#content-notes-body');
    try {
      let notes = info.latestChangelog || '';
      if (!notes.trim()) {
        notes = await call('content_update_changelog', {
          projectId: info.projectId,
          versionId: info.latestVersionId,
          source: info.source,
        });
      }
      body.innerHTML = notes.trim()
        ? releaseNotesHtml(notes)
        : '<span class="muted">这个版本没有提供更新说明，可以到项目页面查看。</span>';
    } catch (err) {
      body.innerHTML = `<span class="muted">${esc(typeof err === 'string' ? err : (err && err.message) || '读取更新说明失败')}</span>`;
    }
  };

  const confirmAndUpdate = async (list, label) => {
    const targets = (list || []).filter(Boolean);
    if (!targets.length || updateBusy) return;
    updateBusy = true;
    const lines = targets.slice(0, 6).map((u) => `· ${u.name}：${updateHint(u)}`).join('\n');
    const more = targets.length > 6 ? `\n…另有 ${targets.length - 6} 项` : '';
    const ok = await askConfirm(
      '确认更新',
      `将${label} ${targets.length} 个内容：\n\n${lines}${more}\n\n` +
      '更新会先下载新文件，成功后才删除旧版本；下载或校验失败会保留旧版本。继续吗？',
      '继续更新'
    );
    if (!ok) {
      updateBusy = false;
      return;
    }
    for (const info of targets) enqueueContentUpdate(info);
    updateBusy = false;
    selected.clear();
    updateSelectionUi();
    toast(`已加入 ${targets.length} 个更新任务，可在任务页查看进度`, 6000);
  };

  const updateSelectionUi = () => {
    // 虚拟滚动时 DOM 里只有可视区的行，计数和全选状态必须按完整列表算。
    const total = isLog() ? 0 : currentItems.length;
    selCount.textContent = selected.size ? `已选 ${selected.size} / ${total} 项` : (total ? `共 ${total} 项` : '');
    selectAllBtn.textContent = total > 0 && selected.size >= total ? '取消全选' : '全选';
    selectAllBtn.classList.toggle('hidden', isLog());
    const disabled = batchBusy || selected.size === 0;
    batchEnable.disabled = disabled;
    batchDisable.disabled = disabled;
    batchDelete.disabled = disabled;
    const showModBatch = kind === 'mod';
    batchEnable.classList.toggle('hidden', !showModBatch);
    batchDisable.classList.toggle('hidden', !showModBatch);
    batchDelete.classList.toggle('hidden', isLog());
    importBtn.classList.toggle('hidden', !importable());
    checkUpdatesBtn.classList.toggle('hidden', isLog());
    dropTip.classList.toggle('hidden', !importable());
    dropTip.textContent = kind === 'mod'
      ? '可拖拽 .jar 到这里；多选后支持批量启用/禁用/删除'
      : kind === 'resourcepack' || kind === 'shader'
        ? '可拖拽 .zip 到这里；多选后支持批量删除'
        : kind === 'world'
          ? '存档请用右上角「地图管理」导入 / 导出 / 重命名 / 删除'
          : '这个分类不支持本地文件导入';

    const available = isLog() ? [] : updatesForKind();
    const names = new Set(available.map((u) => u.name));
    const chosen = [...selected].filter((name) => names.has(name));
    updateBar.classList.toggle('hidden', !available.length);
    updateCount.textContent = available.length ? `可更新 ${available.length} 项` : '';
    selectUpdatesBtn.classList.toggle('hidden', !available.length);
    selectUpdatesBtn.textContent = available.length && chosen.length === available.length
      ? '取消选更新'
      : '全选可更新';
    updateSelectedBtn.textContent = chosen.length ? `更新选中 (${chosen.length})` : '更新选中';
    updateSelectedBtn.disabled = batchBusy || !chosen.length;
    updateAllBtn.textContent = available.length ? `一键更新全部 (${available.length})` : '一键更新全部';
    updateAllBtn.disabled = batchBusy || !available.length;
  };

  const openDir = () => {
    if (isLog()) {
      call('open_instance_logs_dir', { instanceId, category: kind }).catch((err) => toast(String(err), 5000));
    } else {
      call('open_instance_content_dir', { instanceId, kind }).catch((err) => toast(String(err), 5000));
    }
  };

  const paintTabs = () => {
    mask.dataset.contentKind = kind;
    mask.querySelectorAll('[data-kind]').forEach((b) => {
      b.className = `btn ${b.dataset.kind === kind ? '' : 'secondary'} btn-sm`;
    });
    mask.querySelector('#content-open-dir').onclick = openDir;
    const mapMgrBtn = mask.querySelector('#content-map-manager');
    if (mapMgrBtn) {
      mapMgrBtn.classList.toggle('hidden', kind !== 'world');
      mapMgrBtn.onclick = () => openMapManager(instanceId);
    }
    mask.querySelector('#content-diagnose').onclick = async () => {
      try {
        const diagnosis = await call('diagnose_instance', { versionId: instanceId });
        if (diagnosis && diagnosis.summary) {
          showLaunchDiagnosis({ versionId: instanceId, title: '最近日志诊断 · 问题在哪', diagnosis });
        } else {
          toast('最近日志里没有发现常见的启动错误；可以打开日志查看最后几十行', 5000);
        }
      } catch (err) {
        toast(typeof err === 'string' ? err : (err && err.message) || '诊断失败', 6000);
      }
    };
    updateSelectionUi();
  };

  const loadLogs = async () => {
    summary.textContent = '正在读取日志…';
    list.innerHTML = '<div class="loading-text">正在读取实例日志…</div><div class="loading-bar"></div>';
    try {
      const all = await call('list_instance_logs', { instanceId });
      const items = all.filter((x) => x.category === kind);
      summary.textContent = `${kind === 'crash' ? '崩溃报告' : '日志'}共 ${items.length} 个；点击「查看」阅读内容，删除会直接修改实例目录。`;
      list.innerHTML = items.map((it) => {
        const size = it.size > 1024 * 1024
          ? `${(it.size / 1024 / 1024).toFixed(2)} MB`
          : `${(it.size / 1024).toFixed(1)} KB`;
        const time = it.modified ? new Date(it.modified * 1000).toLocaleString('zh-CN') : '';
        return `
          <div class="mgr-row content-row">
            <div class="mgr-info" style="min-width:0;">
              <div class="instance-name" style="font-size:13px;">${esc(it.name)}</div>
              <div class="muted">${size}${time ? ' · ' + esc(time) : ''}</div>
            </div>
            <div class="mgr-actions">
              <button class="btn secondary btn-sm" data-view-log="${esc(it.name)}" data-log-cat="${esc(it.category)}">查看</button>
              <button class="btn secondary btn-sm" data-del-log="${esc(it.name)}" data-log-cat="${esc(it.category)}">删除</button>
            </div>
          </div>`;
      }).join('') || `<div class="muted">这个实例还没有${kind === 'crash' ? '崩溃报告' : '日志'}。</div>`;

      list.querySelectorAll('[data-view-log]').forEach((btn) => {
        btn.onclick = () => openLogViewer(instanceId, btn.dataset.logCat, btn.dataset.viewLog);
      });
      list.querySelectorAll('[data-del-log]').forEach((btn) => {
        btn.onclick = async () => {
          if (!(await askConfirm('删除日志', `确定删除「${btn.dataset.delLog}」吗？此操作不可恢复。`, '删除'))) return;
          btn.disabled = true;
          try {
            await call('delete_instance_log', {
              instanceId, category: btn.dataset.logCat, name: btn.dataset.delLog,
            });
            toast('日志已删除');
            await loadLogs();
          } catch (err) {
            btn.disabled = false;
            toast(typeof err === 'string' ? err : (err && err.message) || '删除失败', 6000);
          }
        };
      });
    } catch (err) {
      summary.textContent = '读取失败';
      list.innerHTML = `<div class="muted">${esc(typeof err === 'string' ? err : (err && err.message) || '读取失败')}</div>`;
    }
  };

  const importContent = async (paths) => {
    const all = (paths || []).map((p) => String(p || '').trim()).filter(Boolean);
    if (!all.length) return;
    const exts = importExts();
    if (!exts.length) {
      toast('这个分类不支持本地文件导入');
      return;
    }
    const accepted = all.filter((p) => exts.some((ext) => p.toLowerCase().endsWith(`.${ext}`)));
    if (!accepted.length) {
      toast(kind === 'mod' ? '模组只接受 .jar 文件；整合包请拖到启动页或实例管理窗口' : `这里只接受 ${exts.map((e) => '.' + e).join(' / ')} 文件`, 7000);
      return;
    }
    try {
      const results = await call('import_instance_content', {
        instanceId, kind, paths: accepted,
      });
      const ok = (results || []).filter((r) => r.ok);
      const failed = (results || []).filter((r) => !r.ok);
      if (ok.length) toast(`已导入 ${ok.length} 个${contentKindLabel(kind)}`, 4500);
      if (failed.length) {
        toast(`有 ${failed.length} 个未导入：${failed[0].message}`, 9000);
      }
      if (all.length > accepted.length) {
        toast(`已忽略 ${all.length - accepted.length} 个不支持的扩展名`, 6000);
      }
      selected.clear();
      await load();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '导入失败', 7000);
    }
  };

  const pickContentFiles = async () => {
    const exts = importExts();
    if (!exts.length) return;
    try {
      const picked = await invoke('plugin:dialog|open', {
        options: {
          multiple: true,
          directory: false,
          title: `选择${contentKindLabel(kind)}文件`,
          filters: [{ name: contentKindLabel(kind), extensions: exts }],
        },
      });
      await importContent(normalizeDialogPaths(picked));
    } catch (err) {
      const manual = window.prompt('无法打开文件选择器，请填写文件绝对路径（多个用换行分隔）：');
      if (manual) await importContent(manual.split(/\r?\n/));
    }
  };

  const load = async () => {
    paintTabs();
    selected.clear();
    updateSelectionUi();
    if (isLog()) return loadLogs();
    list.innerHTML = '<div class="loading-text">正在读取实例内容…</div><div class="loading-bar"></div>';
    try {
      const items = await call('list_instance_content', { instanceId, kind });
      currentItems = items;
      const enabledCount = items.filter((x) => x.enabled).length;
      summary.textContent = kind === 'world'
        ? `存档共 ${items.length} 个；导入 / 导出 / 重命名请用右上角「地图管理」，这里可以直接删除。`
        : `${contentKindLabel(kind)}共 ${items.length} 个${kind === 'mod' ? `，已启用 ${enabledCount} 个` : ''}；禁用 / 删除会直接修改实例目录。`;
      const rowHtml = (it) => {
        const size = it.is_dir ? '文件夹' : `${(it.size / 1024 / 1024).toFixed(2)} MB`;
        const update = updates.get(`${kind}:${it.name}`);
        return `
          <div class="mgr-row content-row">
            <input type="checkbox" class="content-check" data-check="${esc(it.name)}" aria-label="选择 ${esc(it.name)}" ${selected.has(it.name) ? 'checked' : ''} />
            <div class="mgr-info" style="min-width:0;">
              <div class="instance-name" style="font-size:13px;">${esc(it.name)}${it.enabled ? '' : '<span class="badge-ext">已禁用</span>'}${update ? '<span class="badge-ext">可更新</span>' : ''}</div>
              <div class="muted">${size}${it.source ? ` · ${esc(it.source)}` : ''}</div>
              ${update ? `<div class="muted update-diff">${esc(updateHint(update))}</div>` : ''}
            </div>
            <div class="mgr-actions">
              ${update ? `<button class="btn btn-sm" data-update="${esc(it.name)}">更新</button>` : ''}
              ${update ? `<button class="btn secondary btn-sm" data-notes="${esc(it.name)}">说明</button>` : ''}
              ${kind === 'mod' ? `<button class="btn secondary btn-sm" data-toggle="${esc(it.name)}" data-to="${it.enabled ? '0' : '1'}">${it.enabled ? '禁用' : '启用'}</button>` : ''}
              <button class="btn secondary btn-sm" data-del="${esc(it.name)}">删除</button>
            </div>
          </div>`;
      };
      const bindRows = (root) => {
        root.querySelectorAll('[data-check]').forEach((cb) => {
          cb.onchange = () => {
            if (cb.checked) selected.add(cb.dataset.check);
            else selected.delete(cb.dataset.check);
            updateSelectionUi();
          };
        });
        root.querySelectorAll('[data-toggle]').forEach((btn) => {
          btn.onclick = async () => {
            btn.disabled = true;
            try {
              await call('set_instance_content_enabled', {
                instanceId, kind, name: btn.dataset.toggle, enabled: btn.dataset.to === '1',
              });
              toast(btn.dataset.to === '1' ? '已启用模组' : '已禁用模组');
              await load();
            } catch (err) {
              btn.disabled = false;
              toast(typeof err === 'string' ? err : (err && err.message) || '操作失败', 6000);
            }
          };
        });
        root.querySelectorAll('[data-update]').forEach((btn) => {
          btn.onclick = () => {
            const name = btn.dataset.update;
            const info = updates.get(`${kind}:${name}`);
            if (!info) return;
            enqueueContentUpdate(info);
          };
        });
        root.querySelectorAll('[data-notes]').forEach((btn) => {
          btn.onclick = () => {
            const info = updates.get(`${kind}:${btn.dataset.notes}`);
            if (info) showContentNotes(info);
          };
        });
        root.querySelectorAll('[data-del]').forEach((btn) => {
          btn.onclick = async () => {
            if (!(await askConfirm('删除内容', `确定删除「${btn.dataset.del}」吗？此操作不可恢复。`, '删除'))) return;
            btn.disabled = true;
            try {
              await call('delete_instance_content', { instanceId, kind, name: btn.dataset.del });
              toast('已删除');
              await load();
            } catch (err) {
              btn.disabled = false;
              toast(typeof err === 'string' ? err : (err && err.message) || '删除失败', 6000);
            }
          };
        });
      };
      renderVirtualList(list, items, {
        rowHeight: 104,
        threshold: 80,
        render: rowHtml,
        emptyHtml: kind === 'world'
          ? '<div class="muted">这个实例还没有存档。点右上角「地图管理」导入地图压缩包或世界文件夹。</div>'
          : `<div class="muted">这个实例还没有${contentKindLabel(kind)}。${importable() ? '把文件拖进来，或点「导入文件」。' : ''}</div>`,
        afterRender: bindRows,
      });
      updateSelectionUi();
    } catch (err) {
      summary.textContent = '读取失败';
      list.innerHTML = `<div class="muted">${esc(typeof err === 'string' ? err : (err && err.message) || '读取失败')}</div>`;
    }
  };

  const batchAction = async (action, enabled) => {
    const names = [...selected];
    if (!names.length || batchBusy) return;
    if (action === 'delete' && !(await askConfirm('批量删除', `确定删除选中的 ${names.length} 个${contentKindLabel(kind)}吗？此操作不可恢复。`, '删除'))) return;
    batchBusy = true;
    updateSelectionUi();
    try {
      let results = [];
      if (action === 'delete') {
        results = await call('delete_instance_content_batch', { instanceId, kind, names });
      } else {
        results = await call('set_instance_content_enabled_batch', {
          instanceId, kind, names, enabled,
        });
      }
      const ok = (results || []).filter((r) => r.ok).length;
      const failed = (results || []).filter((r) => !r.ok);
      const verb = action === 'delete' ? '删除' : enabled ? '启用' : '禁用';
      if (ok) toast(`已${verb} ${ok} 个${contentKindLabel(kind)}`, 4500);
      if (failed.length) toast(`有 ${failed.length} 个${verb}失败：${failed[0].message}`, 9000);
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '批量操作失败', 7000);
    } finally {
      batchBusy = false;
      selected.clear();
      await load();
    }
  };

  mask.querySelector('#content-mgr-close').onclick = () => closeModal();
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  mask.querySelectorAll('[data-kind]').forEach((b) => {
    b.onclick = () => {
      if (b.dataset.kind === kind) return;
      kind = b.dataset.kind;
      load();
    };
  });
  selectAllBtn.onclick = () => {
    const all = currentItems.length > 0 && currentItems.every((it) => selected.has(it.name));
    selected.clear();
    if (!all) currentItems.forEach((it) => selected.add(it.name));
    list.querySelectorAll('[data-check]').forEach((cb) => { cb.checked = !all; });
    updateSelectionUi();
  };
  selectUpdatesBtn.onclick = () => {
    const names = updatesForKind().map((u) => u.name);
    if (!names.length) return;
    const all = names.every((name) => selected.has(name));
    names.forEach((name) => {
      if (all) selected.delete(name);
      else selected.add(name);
    });
    list.querySelectorAll('[data-check]').forEach((cb) => {
      cb.checked = selected.has(cb.dataset.check);
    });
    updateSelectionUi();
  };
  updateSelectedBtn.onclick = () => confirmAndUpdate(selectedUpdates(), '更新选中的');
  updateAllBtn.onclick = () => confirmAndUpdate(updatesForKind(), '一键更新全部');
  batchEnable.onclick = () => batchAction('enable', true);
  batchDisable.onclick = () => batchAction('enable', false);
  batchDelete.onclick = () => batchAction('delete', false);
  importBtn.onclick = pickContentFiles;
  checkUpdatesBtn.onclick = async () => {
    if (isLog()) return;
    checkUpdatesBtn.disabled = true;
    checkUpdatesBtn.textContent = '检查中…';
    try {
      const found = await call('check_content_updates', { instanceId });
      updates.clear();
      for (const item of found || []) updates.set(`${item.kind}:${item.name}`, item);
      if (updates.size) toast(`发现 ${updates.size} 个可更新内容`, 5000);
      else toast('当前内容都是最新版本', 5000);
      await load();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '检查更新失败', 7000);
    } finally {
      checkUpdatesBtn.disabled = false;
      checkUpdatesBtn.textContent = '检查更新';
    }
  };

  // 拖拽只作用于当前内容页；全局拖拽事件由 init 里的监听器分发到这里。
  mask.__dropHandler = async (paths) => {
    const all = (paths || []).filter(Boolean);
    if (all.some((p) => /\.mrpack$/i.test(p))) {
      closeModal();
      await previewLocalModpack(all.find((p) => /\.mrpack$/i.test(p)));
      return;
    }
    if (importable()) {
      await importContent(all);
      return;
    }
    toast('这个内容分类不支持拖拽导入');
  };

  call('get_instance_dir', { instanceId }).then((info) => {
    const mode = info.external
      ? (info.isolated ? '外部实例 · 版本隔离目录' : '外部实例 · 共享游戏目录')
      : '本启动器实例 · 独立目录';
    const hint = info.external && !info.isolated && info.canToggle ? '（可在实例设置开启版本隔离）' : '';
    mask.querySelector('#content-path').textContent = `${mode}：${info.path}${hint}`;
    mask.querySelector('#content-path').title = info.path;
  }).catch(() => {
    mask.querySelector('#content-path').textContent = '实例目录：读取失败';
  });

  load();

}

/* 地图管理：按实例管理 saves/ 下的世界存档，支持导入 zip/mcworld/文件夹、导出 zip、重命名、删除。 */
async function openMapManager(instanceId) {
  const inst = state.localVersions.find((v) => v.id === instanceId);
  if (!inst) {
    toast('找不到实例，请先刷新实例列表', 5000);
    return;
  }
  if (document.getElementById('modal-mask')) closeModal();

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  // 让全局拖拽逻辑识别这个窗口并把 zip/mcworld/文件夹交给地图导入。
  mask.dataset.contentInstance = instanceId;
  mask.dataset.contentKind = 'world';
  mask.dataset.mapManager = '1';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(820px,94vw);max-height:88vh;overflow:hidden;display:flex;flex-direction:column;">
      <div class="modal-title">地图管理 · ${esc(inst.name)}</div>
      <div class="modal-body" style="flex:1;min-height:0;display:flex;flex-direction:column;">
        <div class="content-tools" style="flex-wrap:wrap;">
          <button class="btn btn-sm" id="map-import-zip" type="button" style="width:auto;">导入地图压缩包</button>
          <button class="btn secondary btn-sm" id="map-import-folder" type="button" style="width:auto;">导入世界文件夹</button>
          <button class="btn secondary btn-sm" id="map-refresh" type="button" style="width:auto;">刷新</button>
          <button class="btn secondary btn-sm" id="map-open-dir" type="button" style="width:auto;">打开 saves 文件夹</button>
        </div>
        <div class="dim" id="map-path" style="margin-top:8px;word-break:break-all;">地图目录：读取中…</div>
        <div class="dim" id="map-summary" style="margin:8px 0 6px;">正在读取地图列表…</div>
        <div class="mgr-list" id="map-list" style="overflow:auto;flex:1;min-height:160px;padding-right:2px;"></div>
        <div class="dim" style="margin-top:8px;line-height:1.6;">支持导入 <code>.zip</code> / <code>.mcworld</code> 压缩包或带 <code>level.dat</code> 的世界文件夹，也可以把压缩包拖进这个窗口。导出会打包成 zip，传给其他人后可直接再导入。</div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="map-close" type="button">关闭</button></div>
    </div>`;
  document.body.appendChild(mask);

  const list = mask.querySelector('#map-list');
  const summary = mask.querySelector('#map-summary');
  const pathEl = mask.querySelector('#map-path');
  let maps = [];

  const gameModeLabel = (mode) => (
    { survival: '生存', creative: '创造', adventure: '冒险', spectator: '旁观' }[mode] || ''
  );
  const fmtMapTime = (sec) => {
    const n = Number(sec);
    if (!Number.isFinite(n) || n <= 0) return '';
    try { return new Date(n * 1000).toLocaleString('zh-CN', { hour12: false }); } catch (_) { return ''; }
  };

  const renderList = () => {
    if (!maps.length) {
      list.innerHTML = '<div class="music-empty">这个实例还没有地图存档。<br>点击上方「导入地图压缩包」或「导入世界文件夹」，也可以把 zip / mcworld 拖进这个窗口。</div>';
      return;
    }
    list.innerHTML = maps.map((m) => {
      const metaParts = [];
      if (m.mcVersion) metaParts.push(`MC ${m.mcVersion}`);
      if (m.gameMode) metaParts.push(gameModeLabel(m.gameMode));
      if (m.hardcore) metaParts.push('硬核');
      metaParts.push(formatBytes(m.sizeBytes || 0));
      metaParts.push(`${m.fileCount || 0} 个文件`);
      const played = fmtMapTime(m.lastPlayed || m.modified);
      if (played) metaParts.push(`最近游玩 ${played}`);
      return `
      <div class="mgr-row">
        <div class="mgr-info" style="min-width:0;flex:1;">
          <div class="instance-name" style="font-size:13px;">${esc(m.name)}</div>
          <div class="muted">${esc(metaParts.join(' · '))}</div>
        </div>
        <div class="mgr-actions">
          <button class="btn secondary btn-sm" type="button" data-map-export="${esc(m.name)}">导出</button>
          <button class="btn secondary btn-sm" type="button" data-map-rename="${esc(m.name)}">重命名</button>
          <button class="btn secondary btn-sm" type="button" data-map-delete="${esc(m.name)}">删除</button>
        </div>
      </div>`;
    }).join('');

    list.querySelectorAll('[data-map-export]').forEach((btn) => {
      btn.onclick = () => exportMap(btn.dataset.mapExport, btn);
    });
    list.querySelectorAll('[data-map-rename]').forEach((btn) => {
      btn.onclick = () => renameMap(btn.dataset.mapRename);
    });
    list.querySelectorAll('[data-map-delete]').forEach((btn) => {
      btn.onclick = () => removeMap(btn.dataset.mapDelete);
    });
  };

  const load = async () => {
    summary.textContent = '正在读取地图列表…';
    try {
      const result = await call('list_instance_maps', { instanceId });
      maps = Array.isArray(result) ? result : [];
      summary.textContent = maps.length
        ? `共 ${maps.length} 张地图 · 导入 / 导出 / 重命名 / 删除会直接修改当前实例的 saves 目录`
        : '还没有地图存档';
      renderList();
    } catch (err) {
      maps = [];
      summary.textContent = `读取地图列表失败：${typeof err === 'string' ? err : (err && err.message) || '未知错误'}`;
      list.innerHTML = '';
    }
  };

  const importPaths = async (rawPaths) => {
    const paths = (Array.isArray(rawPaths) ? rawPaths : [rawPaths])
      .map((p) => String(p || '').trim())
      .filter(Boolean);
    if (!paths.length) return;
    summary.textContent = `正在导入 ${paths.length} 项，请稍候…`;
    try {
      const results = await call('import_instance_maps', { instanceId, paths });
      const listRes = Array.isArray(results) ? results : [];
      const ok = listRes.filter((r) => r && r.ok);
      const failed = listRes.filter((r) => !r || !r.ok);
      if (ok.length) {
        const names = ok.map((r) => r.name).filter(Boolean).slice(0, 3).join('、');
        toast(`已导入 ${ok.length} 张地图${names ? `：${names}${ok.length > 3 ? ' 等' : ''}` : ''}`, 5000);
      }
      if (failed.length) {
        const first = failed[0];
        const msg = first && first.message ? first.message : '未知原因';
        toast(`有 ${failed.length} 项未能导入：${msg}`, 9000);
      }
      if (!ok.length && !failed.length) toast('没有可导入的地图', 5000);
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '导入地图失败', 9000);
    }
    await load();
  };

  const pickSavePath = async (defaultName) => {
    try {
      const selected = await invoke('plugin:dialog|save', {
        options: {
          title: '导出地图',
          defaultPath: defaultName,
          filters: [{ name: 'Minecraft 地图存档', extensions: ['zip'] }],
        },
      });
      const picked = normalizeDialogPaths(selected);
      return picked[0] || '';
    } catch (_) {
      const manual = window.prompt('无法打开保存对话框，请填写导出文件的完整路径（以 .zip 结尾）：', defaultName);
      return manual ? manual.trim() : '';
    }
  };

  const exportMap = async (name, btn) => {
    const dest = await pickSavePath(`${name}.zip`);
    if (!dest) return;
    const oldText = btn.textContent;
    btn.disabled = true;
    btn.textContent = '导出中…';
    try {
      const saved = await call('export_instance_map', { instanceId, name, dest });
      toast(`地图「${name}」已导出：${saved}`, 6000);
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '导出地图失败', 9000);
    } finally {
      btn.disabled = false;
      btn.textContent = oldText || '导出';
    }
  };

  const renameMap = async (oldName) => {
    const input = window.prompt('输入新的地图名称（不能包含 \\ / : * ? " < > |，首尾不能是点号）：', oldName);
    if (input === null) return;
    const name = input.trim();
    if (!name || name === oldName) return;
    try {
      await call('rename_instance_map', { instanceId, oldName, newName: name });
      toast(`地图已重命名为「${name}」`, 4000);
      await load();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '重命名地图失败', 8000);
    }
  };

  const removeMap = async (name) => {
    const ok = await askConfirm(
      '删除地图',
      `确定删除地图「${name}」吗？地图文件夹和里面的所有区域文件都会被删除，此操作不可恢复。`,
      '删除',
    );
    if (!ok) return;
    try {
      await call('delete_instance_map', { instanceId, name });
      toast(`地图「${name}」已删除`, 4000);
      await load();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '删除地图失败', 8000);
    }
  };

  const pickMapArchives = async () => {
    try {
      const picked = await invoke('plugin:dialog|open', {
        options: {
          multiple: true,
          directory: false,
          title: '选择地图压缩包',
          filters: [{ name: 'Minecraft 地图存档', extensions: ['zip', 'mcworld'] }],
        },
      });
      await importPaths(normalizeDialogPaths(picked));
    } catch (_) {
      const manual = window.prompt('无法打开文件选择器，请填写地图压缩包的完整路径（多个用换行分隔）：');
      if (manual) await importPaths(manual.split(/\r?\n/));
    }
  };

  const pickMapFolder = async () => {
    try {
      const picked = await invoke('plugin:dialog|open', {
        options: {
          multiple: false,
          directory: true,
          title: '选择世界文件夹（需包含 level.dat）',
        },
      });
      await importPaths(normalizeDialogPaths(picked));
    } catch (_) {
      const manual = window.prompt('无法打开文件夹选择器，请填写世界文件夹的完整路径：');
      if (manual && manual.trim()) await importPaths([manual.trim()]);
    }
  };

  mask.querySelector('#map-import-zip').onclick = pickMapArchives;
  mask.querySelector('#map-import-folder').onclick = pickMapFolder;
  mask.querySelector('#map-refresh').onclick = () => load();
  mask.querySelector('#map-open-dir').onclick = async () => {
    try {
      await call('open_instance_maps_dir', { instanceId });
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '打开 saves 文件夹失败', 7000);
    }
  };
  mask.querySelector('#map-close').onclick = () => closeModal();
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  mask.__dropHandler = async (paths) => { await importPaths(paths); };

  call('get_instance_dir', { instanceId }).then((info) => {
    if (info && info.path) pathEl.textContent = `地图目录：${info.path}/saves`;
  }).catch(() => {
    pathEl.textContent = '地图目录：实例目录/saves';
  });

  load();
}

/* 日志阅读器：独立遮罩，关闭时不影响下面的内容管理窗口。 */
async function openLogViewer(instanceId, category, name) {
  let text;
  try {
    text = await call('read_instance_log', { instanceId, category, name });
  } catch (_) {
    return;
  }
  const mask = document.createElement('div');
  mask.id = 'log-viewer-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(900px,94vw);max-height:90vh;overflow:hidden;display:flex;flex-direction:column;">
      <div class="modal-title">${category === 'crash' ? '崩溃报告' : '日志'} · ${esc(name)}</div>
      <div class="modal-body" style="flex:1;min-height:0;">
        <pre class="log-view">${esc(text)}</pre>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="log-open-dir">打开文件夹</button>
        <button class="btn" id="log-view-close">关闭</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  mask.querySelector('#log-view-close').onclick = () => mask.remove();
  mask.querySelector('#log-open-dir').onclick = () => {
    call('open_instance_logs_dir', { instanceId, category }).catch((err) => toast(String(err), 5000));
  };
  mask.addEventListener('click', (e) => { if (e.target === mask) mask.remove(); });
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

/* 启动诊断日志查看器：把最近的前后端诊断记录显示出来。 */
async function openDiagLogViewer() {
  let text = '';
  try {
    text = await invoke('read_ui_log');
  } catch (err) {
    text = `读取诊断日志失败：${(err && (err.message || err)) || err}`;
  }
  const mask = document.createElement('div');
  mask.id = 'diag-viewer-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(900px,94vw);max-height:90vh;overflow:hidden;display:flex;flex-direction:column;">
      <div class="modal-title">启动诊断日志（把这里的内容发给开发者）</div>
      <div class="modal-body" style="flex:1;min-height:0;">
        <pre class="log-view">${esc(text)}</pre>
      </div>
      <div class="modal-actions">
        <button class="btn" id="diag-log-close">关闭</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  mask.querySelector('#diag-log-close').onclick = () => mask.remove();
  mask.addEventListener('click', (e) => { if (e.target === mask) mask.remove(); });
}

// 关闭弹窗并清理遮罩。
function closeModal() {
  cancelMsAuth();
  // 关闭预检弹窗（Esc / 点遮罩）时视为取消启动。
  if (state.preflightResolve) {
    const resolve = state.preflightResolve;
    state.preflightResolve = null;
    resolve(false);
  }
  // 可能残留多个遮罩（反复开关弹窗时），全部移除避免挡住点击。
  document.querySelectorAll('#modal-mask').forEach((m) => m.remove());
}

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && document.getElementById('modal-mask')) {
    e.preventDefault();
    closeModal();
  }
});

function closeBtnHandler(mask) {
  const btn = mask.querySelector('#acc-cancel, #set-cancel');
  if (btn) btn.onclick = () => { stopMsPoll(); closeModal(); };
}

async function openInstanceSettings(instanceId) {
  const id = instanceId || state.selectedInstance;
  if (!id) { toast('请先选择要设置的实例'); return; }
  if (document.getElementById('modal-mask')) closeModal();

  let opts;
  try {
    opts = await call('get_instance_options', { versionId: id });
  } catch (_) {
    return; // 错误已由 call 提示
  }
  let dirInfo = null;
  try {
    dirInfo = await call('get_instance_dir', { instanceId: id });
  } catch (_) { /* 目录信息读不到时仍允许改语言和启动行为 */ }

  const inst = (state.localVersions || []).find((x) => x.id === id);
  const qpKind = (inst && inst.quick_play_kind) || '';
  const qpTarget = (inst && inst.quick_play_target) || '';
  const qpSupported = !inst || !inst.mc_version || compareMcVersion(inst.mc_version, '1.20') >= 0;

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
          <label>游戏目录</label>
          <div class="dim path-line" title="${esc(dirInfo ? dirInfo.path : '')}">${esc(dirInfo ? dirInfo.path : '读取失败')}</div>
          ${dirInfo && dirInfo.canToggle ? `
            <label class="check-row" style="margin-top:8px;">
              <input type="checkbox" id="set-isolated" ${dirInfo.isolated ? 'checked' : ''} />
              <span>版本隔离：模组、资源包、光影、存档和日志放在该实例自己的 <code>versions/&lt;id&gt;</code> 目录</span>
            </label>
            <div class="dim">关闭后读取外部启动器的公共 <code>mods</code> / <code>saves</code>；本启动器下载的实例始终隔离。</div>
          ` : '<div class="dim">本启动器实例始终使用独立目录（版本隔离）。</div>'}
        </div>
        <div class="field">
          <label>游戏语言</label>
          <select id="set-lang">${optionsHtml}</select>
          <div class="dim">保存后写入该实例的 options.txt，下次启动生效。</div>
        </div>
        <div class="field">
          <label>实例 Java 路径（留空自动检测，缺失时自动安装）</label>
          <input type="text" id="set-java" value="${esc(opts.javaPath || '')}" placeholder="例如 /usr/lib/jvm/java-17-openjdk/bin/java" />
          <div class="dim">优先于设置页的全局 Java；留空时按游戏版本自动选择，找不到匹配版本会自动下载 JRE。</div>
        </div>
        <div class="field">
          <label>实例内存（MB，留空跟随全局；初始堆填 0 = 按需分配）</label>
          <div class="row">
            <input type="number" id="set-minmem" value="${opts.minMemoryMb ?? ''}" placeholder="初始堆（0 = 按需）" min="0" style="flex:1;" />
            <input type="number" id="set-maxmem" value="${opts.maxMemoryMb ?? ''}" placeholder="推荐最大 ${opts.recommendedMaxMb}" min="1" style="flex:1;" />
            <button class="btn secondary" id="set-mem-recommend" style="width:auto;min-width:92px;white-space:nowrap;">使用推荐</button>
          </div>
          <div class="dim" id="set-mem-hint">${esc(opts.memoryAdvice || '')}</div>
        </div>
        <div class="field">
          <label>启动行为</label>
          <label class="check-row">
            <input type="checkbox" id="set-skip" ${opts.skipOnboarding ? 'checked' : ''} />
            <span>跳过首次启动的开场提示（旁白 / 无障碍选项页）</span>
          </label>
          ${opts.fileExists ? '' : '<div class="dim">该实例还没启动过，保存后会预生成 options.txt。</div>'}
        </div>
        ${qpSupported ? `
        <div class="field">
          <label>快速进入（启动后直接进入存档 / 服务器，HMCL 快速游玩同款）</label>
          <div class="row" style="align-items:stretch;">
            <select id="set-qp-kind" style="flex:0 0 44%;min-width:0;">
              <option value="" ${!qpKind ? 'selected' : ''}>不启用（进入主菜单）</option>
              <option value="singleplayer" ${qpKind === 'singleplayer' ? 'selected' : ''}>直接进入单人存档</option>
              <option value="multiplayer" ${qpKind === 'multiplayer' ? 'selected' : ''}>直接进入多人服务器</option>
            </select>
            <div id="set-qp-target-box" style="flex:1;min-width:0;"></div>
          </div>
          <div class="dim">写入 Minecraft 1.20+ 的 --quickPlaySingleplayer / --quickPlayMultiplayer 参数；存档列表来自当前实例的 saves/。</div>
        </div>` : `
        <div class="field">
          <label>快速进入</label>
          <div class="dim">当前游戏版本（${esc(inst ? inst.mc_version : '')}）低于 1.20，不支持快速进入；升级游戏版本后可用。</div>
        </div>`}
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="set-cancel">取消</button>
        <button class="btn" id="set-save">保存</button>
      </div>
    </div>`;

  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  document.body.appendChild(mask);

  // 快速进入：单人存档下拉 / 多人服务器地址输入，随类型切换。
  const qpKindSel = document.getElementById('set-qp-kind');
  const qpTargetBox = document.getElementById('set-qp-target-box');
  let qpWorlds = [];
  let qpWorldsLoaded = false;
  let qpWorldsError = '';
  let qpWorldValue = qpKind === 'singleplayer' ? qpTarget : '';
  let qpServerValue = qpKind === 'multiplayer' ? qpTarget : '';

  const renderQpTarget = () => {
    if (!qpKindSel || !qpTargetBox) return;
    const kind = qpKindSel.value;
    if (kind === 'singleplayer') {
      let worldOpts = qpWorlds
        .map((name) => `<option value="${esc(name)}" ${name === qpWorldValue ? 'selected' : ''}>${esc(name)}</option>`)
        .join('');
      if (qpWorldValue && !qpWorlds.includes(qpWorldValue)) {
        worldOpts = `<option value="${esc(qpWorldValue)}" selected>${esc(qpWorldValue)}（不在 saves 中）</option>${worldOpts}`;
      }
      const firstLabel = !qpWorldsLoaded
        ? '正在读取存档…'
        : (qpWorlds.length ? '选择存档…' : (qpWorldsError || 'saves 里没有存档，请先创建或导入地图'));
      qpTargetBox.innerHTML = `<select id="set-qp-world"><option value="">${esc(firstLabel)}</option>${worldOpts}</select>`;
      const worldSel = qpTargetBox.querySelector('#set-qp-world');
      if (worldSel) worldSel.onchange = () => { qpWorldValue = worldSel.value; };
    } else if (kind === 'multiplayer') {
      qpTargetBox.innerHTML = `<input type="text" id="set-qp-server" placeholder="例如 play.example.com 或 host:port" value="${esc(qpServerValue)}" autocomplete="off" spellcheck="false" />`;
      const serverInput = qpTargetBox.querySelector('#set-qp-server');
      if (serverInput) serverInput.oninput = () => { qpServerValue = serverInput.value; };
    } else {
      qpTargetBox.innerHTML = '<div class="dim" style="display:flex;align-items:center;min-height:34px;padding:0 2px;">正常进入游戏主菜单</div>';
    }
  };
  const loadQpWorlds = () => {
    if (!qpTargetBox) return;
    qpWorldsLoaded = false;
    qpWorldsError = '';
    renderQpTarget();
    call('list_instance_maps', { instanceId: id }).then((maps) => {
      qpWorlds = (Array.isArray(maps) ? maps : []).map((m) => m && m.name).filter(Boolean);
      qpWorldsLoaded = true;
      if (qpKindSel && qpKindSel.value === 'singleplayer') renderQpTarget();
    }).catch(() => {
      qpWorldsLoaded = true;
      qpWorldsError = '读取存档列表失败，可手动到地图管理里查看';
      if (qpKindSel && qpKindSel.value === 'singleplayer') renderQpTarget();
    });
  };
  if (qpKindSel) {
    qpKindSel.onchange = () => {
      if (qpKindSel.value === 'singleplayer' && !qpWorldsLoaded) loadQpWorlds();
      else renderQpTarget();
    };
    renderQpTarget();
    if (qpKind === 'singleplayer') loadQpWorlds();
  }

  document.getElementById('set-cancel').onclick = closeModal;
  document.getElementById('set-mem-recommend').onclick = () => {
    document.getElementById('set-minmem').value = opts.recommendedMinMb || 0;
    document.getElementById('set-maxmem').value = opts.recommendedMaxMb;
  };
  document.getElementById('set-save').onclick = async () => {
    const lang = document.getElementById('set-lang').value;
    const skip = document.getElementById('set-skip').checked;
    const isolateBox = document.getElementById('set-isolated');
    const javaPath = document.getElementById('set-java').value.trim();
    const minRaw = document.getElementById('set-minmem').value.trim();
    const maxRaw = document.getElementById('set-maxmem').value.trim();
    const minMem = minRaw ? Number(minRaw) : null;
    const maxMem = maxRaw ? Number(maxRaw) : null;
    if (minMem !== null && (!Number.isInteger(minMem) || minMem < 0)) { toast('初始内存需为不小于 0 的整数 MB'); return; }
    if (maxMem !== null && (!Number.isInteger(maxMem) || maxMem <= 0)) { toast('最大内存需为正整数 MB'); return; }
    if (minMem !== null && maxMem !== null && minMem > maxMem) { toast('初始内存不能大于最大内存'); return; }
    let nextQpKind = '';
    let nextQpTarget = '';
    if (qpKindSel) {
      nextQpKind = qpKindSel.value;
      if (nextQpKind === 'singleplayer') {
        const worldSel = document.getElementById('set-qp-world');
        nextQpTarget = worldSel ? worldSel.value.trim() : '';
      } else if (nextQpKind === 'multiplayer') {
        const serverInput = document.getElementById('set-qp-server');
        nextQpTarget = serverInput ? serverInput.value.trim() : '';
      }
      if (nextQpKind && !nextQpTarget) {
        toast(nextQpKind === 'singleplayer'
          ? '请选择一个要进入的单人存档（saves 里没有存档时请先创建或导入地图）'
          : '请填写要进入的服务器地址，例如 play.example.com 或 host:port');
        return;
      }
    }
    try {
      if (isolateBox) {
        await call('set_instance_isolation', { instanceId: id, isolated: isolateBox.checked });
      }
      await call('save_instance_options', { versionId: id, lang, skipOnboarding: skip, javaPath, minMemoryMb: minMem, maxMemoryMb: maxMem });
      if (qpKindSel) {
        await call('set_instance_quick_play', { instanceId: id, kind: nextQpKind, target: nextQpTarget });
        await refreshInstancesLocal();
      }
      closeModal();
      if (state.view === 'play') render();
      toast('实例设置已保存，下次启动生效');
    } catch (_) { /* 错误已提示 */ }
  };
}

// 根据诊断规则给出一个最直接的修复入口，避免玩家自己去找页面。
function diagnosisFix(rule) {
  switch (rule) {
    case 'java-version':
    case 'java-missing':
    case 'java-install-failed':
      return { label: '去下载 / 选择 Java', type: 'java' };
    case 'memory-config':
    case 'out-of-memory':
    case 'jvm-args':
    case 'spawn-failed':
      return { label: '打开实例设置', type: 'settings' };
    case 'missing-dependency':
    case 'duplicate-mod':
    case 'incompatible-mod':
    case 'bad-mod-file':
    case 'mixin-error':
    case 'mod-load-failed':
    case 'loader-mismatch':
      return { label: '打开模组管理', type: 'mods' };
    case 'missing-class':
    case 'missing-assets':
    case 'download-failed':
    case 'missing-game':
      return { label: '去下载页修复', type: 'download' };
    case 'auth':
      return { label: '打开账号管理', type: 'auth' };
    default:
      return null;
  }
}

function runDiagnosisFix(type, versionId) {
  closeModal();
  if (type === 'java') { switchView('java'); return; }
  if (type === 'download') { switchView('download'); return; }
  if (type === 'auth') { openAccountManager(); return; }
  const id = versionId || state.selectedInstance;
  if (!id) { toast('没有找到对应的实例，请手动到左侧页面处理'); return; }
  if (type === 'settings') { openInstanceSettings(id); return; }
  if (type === 'mods') { openContentManager(id, 'mod'); return; }
}

function showLaunchDiagnosis(payload) {
  const p = payload || {};
  const d = p.diagnosis || {};
  if (!d.summary) {
    toast('没有从日志里发现常见的启动错误，可以打开日志查看最后几十行', 5000);
    return;
  }
  if (document.getElementById('modal-mask')) closeModal();
  const evidence = (d.evidence || []).filter(Boolean);
  const suggestions = (d.suggestions || []).filter(Boolean);
  const fix = diagnosisFix(d.rule);
  const versionId = p.versionId || state.selectedInstance || '';
  const title = p.title || '游戏异常退出 · 问题在哪';
  const severityClass = d.severity === 'warning' ? ' warning' : '';
  const metaBits = [];
  if (p.code == null) metaBits.push('游戏进程还没有启动就被拦下了');
  else metaBits.push(`游戏退出代码：${p.code}`);
  if (versionId) metaBits.push(`实例：${esc(versionId)}`);
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card">
      <div class="modal-title">${esc(title)}</div>
      <div class="modal-body">
        <div class="field">
          <div class="diag-summary${severityClass}">${esc(d.summary)}</div>
          <div class="dim diag-meta">${metaBits.join(' · ')}</div>
        </div>
        ${suggestions.length ? `<div class="field"><label>可以这样解决</label><ul class="diag-list">${suggestions.map((x) => `<li>${esc(x)}</li>`).join('')}</ul></div>` : ''}
        ${evidence.length ? `<details class="diag-details"><summary>查看日志依据（${evidence.length} 行，默认折叠）</summary><pre class="diag-evidence">${esc(evidence.join('\n'))}</pre></details>` : ''}
      </div>
      <div class="modal-actions">
        ${versionId ? '<button class="btn secondary" id="diag-log">打开日志</button>' : ''}
        <button class="btn${fix ? ' secondary' : ''}" id="diag-close">${fix ? '关闭' : '知道了'}</button>
        ${fix ? `<button class="btn" id="diag-fix">${esc(fix.label)}</button>` : ''}
      </div>
    </div>`;
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  document.body.appendChild(mask);
  document.getElementById('diag-close').onclick = closeModal;
  const logBtn = document.getElementById('diag-log');
  if (logBtn) {
    logBtn.onclick = () => {
      const id = versionId;
      closeModal();
      if (id) openContentManager(id, 'log');
    };
  }
  const fixBtn = document.getElementById('diag-fix');
  if (fixBtn && fix) fixBtn.onclick = () => runDiagnosisFix(fix.type, versionId);
}

function contentKindLabel(kind) {
  return { mod: '模组', modpack: '整合包', shader: '光影', resourcepack: '资源包', world: '存档', log: '日志', crash: '崩溃报告' }[kind] || '内容';
}

const RELEASE_CHANNELS = {
  release: { label: '正式版', cls: 'release' },
  beta: { label: '测试版', cls: 'beta' },
  alpha: { label: '预览版', cls: 'alpha' },
};

function releaseBadge(type) {
  const ch = RELEASE_CHANNELS[type];
  if (!ch) return '';
  return `<span class="badge-channel ${ch.cls}">${ch.label}</span>`;
}

function dependencySummary(v, kind) {
  // 只有模组 / 整合包会声明前置；光影、资源包、存档不显示这一行。
  if (kind !== 'mod' && kind !== 'modpack') return '';
  const deps = Array.isArray(v.dependencies) ? v.dependencies : [];
  const of = (k) => deps.filter((d) => d && d.kind === k);
  const req = of('required');
  const opt = of('optional');
  const emb = of('embedded');
  const inc = of('incompatible');
  if (!req.length && !opt.length && !emb.length && !inc.length) {
    return '<div class="dep-line dim">前置：无</div>';
  }
  const depName = (d) => {
    const name = d.name || d.project_id || '未知';
    if (!d.project_id) return esc(name);
    return `<button type="button" class="dep-link" data-dep-project="${esc(d.project_id)}" data-dep-name="${esc(name)}" aria-label="查看 ${esc(name)} 的可用版本">${esc(name)}</button>`;
  };
  const names = (arr) => arr.slice(0, 4).map(depName).join('、') +
    (arr.length > 4 ? ` 等 ${arr.length} 个` : '');
  const all = deps.map((d) => `${({ required: '前置', optional: '可选', embedded: '内置', incompatible: '不兼容' })[d.kind] || d.kind}：${d.name || d.project_id || '未知'}`).join('；');
  const bits = [];
  if (req.length) bits.push(`前置：${names(req)}`);
  if (opt.length) bits.push(`可选 ${opt.length}`);
  if (emb.length) bits.push(`内置 ${emb.length}`);
  if (inc.length) bits.push(`<span class="dep-incompatible">不兼容：${names(inc)}</span>`);
  return `<div class="dep-line" title="${esc(all)}">${bits.join('<span class="dim"> · </span>')}</div>`;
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
        ${a.kind === 'microsoft' ? '<button class="btn secondary btn-sm" data-act="profile">皮肤/披风</button>' : ''}
        ${a.kind === 'microsoft' ? '<button class="btn secondary btn-sm" data-act="refresh">刷新令牌</button>' : ''}
        ${a.kind === 'offline' ? '' : '<button class="btn secondary btn-sm" data-act="avatar">刷新头像</button>'}
        <button class="btn secondary btn-sm danger" data-act="remove">删除</button>
      </div>
    </div>`).join('');
}

function fileToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error('读取皮肤文件失败'));
    reader.readAsDataURL(file);
  });
}

function capeCardsHtml(profile) {
  if (!profile.capes.length) {
    return '<div class="dim">这个账号还没有可用披风。购买 / 活动获得的披风会出现在这里。</div>';
  }
  return profile.capes.map((cape) => `
    <div class="cape-card ${cape.id === profile.cape_id ? 'active' : ''}">
      ${cape.url ? `<img src="${esc(cape.url)}" alt="${esc(cape.alias || '披风')}">` : '<div class="cape-placeholder">披风</div>'}
      <div class="cape-name">${esc(cape.alias || '披风')}</div>
      <button class="btn secondary btn-sm" data-cape="${esc(cape.id)}" ${cape.id === profile.cape_id ? 'disabled' : ''}>
        ${cape.id === profile.cape_id ? '当前装备' : '使用'}
      </button>
    </div>`).join('');
}

async function openProfileManager(account) {
  closeModal();
  const accountId = account.id;
  let profile = null;

  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(880px,95vw);max-height:90vh;overflow:auto;">
      <div class="modal-title">皮肤与披风 · ${esc(account.name)}</div>
      <div class="modal-body">
        <div class="dim" style="margin-bottom:12px;">微软正版账号可直接上传 64×64 或 64×32 的 PNG 皮肤，并在已拥有的披风之间切换。第三方账号请到认证服务器管理。</div>
        <div class="profile-grid">
          <section class="profile-pane">
            <div class="profile-pane-title">皮肤</div>
            <div class="skin-row">
              <img id="pf-skin" class="skin-preview" alt="当前皮肤">
              <div class="skin-controls">
                <div class="dim" id="pf-model">当前模型：Classic</div>
                <label class="file-pick">
                  <span>选择 PNG 皮肤</span>
                  <input type="file" id="pf-file" accept="image/png">
                </label>
                <select id="pf-variant" class="select">
                  <option value="classic">Classic（经典）</option>
                  <option value="slim">Slim（纤细）</option>
                </select>
                <div class="profile-buttons">
                  <button class="btn" id="pf-upload">上传皮肤</button>
                  <button class="btn secondary" id="pf-reset">恢复默认</button>
                </div>
                <div class="dim" id="pf-status"></div>
              </div>
            </div>
          </section>
          <section class="profile-pane">
            <div class="profile-pane-title">披风</div>
            <div id="pf-capes" class="cape-grid"><div class="dim">正在读取披风列表…</div></div>
            <div class="profile-buttons" style="margin-top:10px;">
              <button class="btn secondary" id="pf-cape-off" disabled>卸下披风</button>
            </div>
          </section>
        </div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="pf-close">关闭</button>
      </div>
    </div>`;
  document.body.appendChild(mask);

  const el = (sel) => mask.querySelector(sel);
  const render = (next) => {
    profile = next;
    const skin = el('#pf-skin');
    if (next.skin_url) {
      skin.src = next.skin_url;
      skin.classList.remove('empty');
    } else {
      skin.removeAttribute('src');
      skin.classList.add('empty');
    }
    el('#pf-model').textContent = `当前模型：${next.skin_variant === 'slim' ? 'Slim' : 'Classic'}`;
    el('#pf-variant').value = next.skin_variant === 'slim' ? 'slim' : 'classic';
    el('#pf-capes').innerHTML = capeCardsHtml(next);
    el('#pf-cape-off').disabled = !next.cape_id;
    el('#pf-status').textContent = next.cape_id
      ? `当前披风：${(next.capes.find((c) => c.id === next.cape_id) || {}).alias || next.cape_id}`
      : '当前没有装备披风';

    el('#pf-capes').querySelectorAll('button[data-cape]').forEach((btn) => {
      btn.onclick = async () => {
        btn.disabled = true;
        btn.textContent = '应用中…';
        try {
          const updated = await call('set_account_cape', { accountId, capeId: btn.dataset.cape });
          render(updated);
          toast('披风已更新');
        } catch (_) {
          btn.disabled = false;
          btn.textContent = '使用';
        }
      };
    });
  };

  const refreshAvatar = async () => {
    avatarCache.delete(accountId);
    try {
      const url = await call('get_account_avatar', { accountId, force: true });
      avatarCache.set(accountId, url);
      await hydrateAvatars();
    } catch (_) { /* 默认皮肤或网络失败时保持占位 */ }
  };

  el('#pf-close').onclick = () => { closeModal(); openAccountManager(); };
  mask.addEventListener('click', (e) => {
    if (e.target === mask) { closeModal(); openAccountManager(); }
  });

  el('#pf-upload').onclick = async () => {
    const file = el('#pf-file').files[0];
    if (!file) { toast('先选择一个 PNG 皮肤文件'); return; }
    if (file.size > 24 * 1024) { toast('皮肤文件不能超过 24 KB'); return; }
    const btn = el('#pf-upload');
    btn.disabled = true;
    btn.textContent = '上传中…';
    el('#pf-status').textContent = '正在上传并应用皮肤…';
    try {
      const dataUrl = await fileToDataUrl(file);
      const updated = await call('upload_account_skin', {
        accountId,
        pngBase64: dataUrl,
        variant: el('#pf-variant').value,
      });
      render(updated);
      await refreshAvatar();
      toast('皮肤已上传');
    } catch (_) {
      el('#pf-status').textContent = '上传失败，请检查文件尺寸与网络';
    }
    btn.disabled = false;
    btn.textContent = '上传皮肤';
  };

  el('#pf-reset').onclick = async () => {
    const btn = el('#pf-reset');
    btn.disabled = true;
    btn.textContent = '恢复中…';
    try {
      const updated = await call('reset_account_skin', { accountId });
      render(updated);
      await refreshAvatar();
      toast('已恢复默认皮肤');
    } catch (_) { /* 错误已提示 */ }
    btn.disabled = false;
    btn.textContent = '恢复默认';
  };

  el('#pf-cape-off').onclick = async () => {
    const btn = el('#pf-cape-off');
    btn.disabled = true;
    btn.textContent = '卸下中…';
    try {
      const updated = await call('set_account_cape', { accountId, capeId: null });
      render(updated);
      toast('已卸下披风');
    } catch (_) { /* 错误已提示 */ }
    btn.disabled = false;
    btn.textContent = '卸下披风';
  };

  try {
    render(await call('get_account_profile', { accountId }));
  } catch (_) {
    closeModal();
  }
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

        if (act === 'profile') {
          openProfileManager(account);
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
  // 官方公共客户端 ID 即使被显式填进设置，也仍然走设备码，不当作自定义 Azure 应用。
  const hasCustomClientId = !!customClientId && customClientId !== '00000000402b5328';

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
          <div class="dim">
            ${hasCustomClientId
              ? '点击「微软登录」会用系统默认浏览器打开微软官方授权页，授权完成后自动回到启动器；不会使用启动器内嵌浏览器。'
              : '点击「微软登录」会用系统默认浏览器打开微软官方页面，并显示一次性代码；输入代码完成授权后自动回到启动器。不会使用启动器内嵌浏览器，也不需要自己注册 Azure 应用。'}
          </div>
          <div id="ms-browser-box" class="ms-box hidden">
            <div id="ms-browser-fallback">浏览器没有自动打开？<a href="#" id="ms-auth-link">点此打开微软登录页</a></div>
            <div class="dim" id="ms-browser-status">等待微软授权…</div>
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
          <div class="dim" style="margin-top:8px;">
            ${hasCustomClientId
              ? `当前使用自定义 Client ID：${esc(customClientId)}`
              : '使用微软官方 Minecraft 公共客户端，授权页显示 “Minecraft”，不会显示其他启动器名称。'}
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
    submit.textContent = activeTab === 'microsoft' ? '微软登录' : '确认添加';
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
        // 官方公共客户端走系统浏览器设备码；自定义 Azure 应用走本机回调，
        // 两条路径都不会打开启动器内嵌浏览器。
        if (hasCustomClientId) {
          await startMsBrowserLogin(mask, submit);
        } else {
          await startMsLogin(mask, submit);
        }
        return;
      }
      await refreshAccountsAndClose('账号已添加');
    } catch (_) {
      submit.disabled = false;
      submit.textContent = activeTab === 'microsoft' ? '微软登录' : '确认添加';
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
  const fallback = mask.querySelector('#ms-browser-fallback');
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
  if (info.embedded) {
    statusEl.textContent = '登录会话异常，请重新登录';
    submit.disabled = false;
    submit.textContent = '重新登录';
    return;
  }
  activeMsAuthId = info.loginId;

  const opened = await openMsLoginPage(info.authUrl);
  link.href = info.authUrl;
  link.onclick = (e) => { e.preventDefault(); openMsLoginPage(info.authUrl); };
  if (fallback) fallback.classList.remove('hidden');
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
  box.classList.remove('hidden');

  submit.disabled = true;
  submit.textContent = '获取代码…';
  let info;
  try {
    info = await call('ms_login_start');
  } catch (err) {
    statusEl.textContent = typeof err === 'string' ? err : '无法获取微软登录代码';
    submit.disabled = false;
    submit.textContent = '重新登录';
    return;
  }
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
      const res = await call('ms_login_poll', {
        deviceCode: info.deviceCode,
        clientId: info.clientId,
      });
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

function setLaunchProgress(pct, text, active = true) {
  state.launchProgress = { active, pct: Math.max(0, Math.min(100, Math.round(pct))), text };
  const box = document.getElementById('launch-progress');
  const bar = document.getElementById('launch-progress-bar');
  const pctEl = document.getElementById('launch-progress-pct');
  const textEl = document.getElementById('launch-progress-text');
  if (box) box.classList.toggle('hidden', !active);
  if (bar) bar.style.width = `${state.launchProgress.pct}%`;
  if (pctEl) pctEl.textContent = `${state.launchProgress.pct}%`;
  if (textEl) textEl.textContent = text;
}

function confirmPreflight(versionId) {
  return new Promise(async (resolve) => {
    let report;
    uiDiag(`[ui] 预检请求发送 ${versionId}`);
    try {
      // 预检只是提示：最多等 4 秒，超时/失败都直接继续启动，不能把“点启动”卡死。
      // 用 invoke 直接调用，避免 call() 在超时/失败时先弹一条原始错误 toast。
      report = await Promise.race([
        invoke('preflight_instance', { versionId }),
        new Promise((_, reject) => setTimeout(() => reject(new Error('预检超时（4 秒）')), 4000)),
      ]);
      uiDiag(`[ui] 预检返回 issues=${((report && report.issues) || []).length}`);
    } catch (err) {
      uiDiag(`[ui] 预检失败或超时，直接继续启动：${(err && (err.message || err)) || 'unknown'}`);
      resolve(true); // 预检失败不阻断启动
      return;
    }
    const issues = (report && report.issues) || [];
    if (!issues.length) { resolve(true); return; }
    if (document.getElementById('modal-mask')) closeModal();
    state.preflightResolve = resolve;
    // 错误排在前面，弹窗里最多直接列出 4 条，其余折叠，避免一打开就是一大片清单。
    const ordered = [...issues].sort((a, b) => (a.severity === 'error' ? -1 : 1) - (b.severity === 'error' ? -1 : 1));
    const errors = ordered.filter((i) => i.severity === 'error');
    const visible = ordered.slice(0, 4);
    const rest = ordered.slice(4);
    const itemHtml = (i) => `<li><b class="${i.severity === 'error' ? 'diag-issue-error' : 'diag-issue-warn'}">${i.severity === 'error' ? '错误' : '警告'}</b> · ${esc(i.message)}${i.files && i.files.length ? `<span class="dim">（${esc(i.files.slice(0, 3).join('、'))}）</span>` : ''}</li>`;
    const mask = document.createElement('div');
    mask.id = 'modal-mask';
    mask.className = 'modal-mask';
    mask.innerHTML = `
      <div class="modal-card">
        <div class="modal-title">启动前模组预检</div>
        <div class="modal-body">
          <div class="field">
            <label>发现 ${issues.length} 个问题（${errors.length} 个可能导致崩溃）</label>
            <div class="dim">共检查 ${report.modCount || 0} 个模组。修复后启动更稳，也可以忽略并继续。</div>
          </div>
          <div class="field">
            <label>先看最关键的 ${visible.length} 条</label>
            <ul class="diag-list">${visible.map(itemHtml).join('')}</ul>
            ${rest.length ? `<details class="diag-details"><summary>还有 ${rest.length} 条问题（点击展开）</summary><ul class="diag-list diag-list-nested">${rest.map(itemHtml).join('')}</ul></details>` : ''}
          </div>
        </div>
        <div class="modal-actions">
          <button class="btn secondary" id="preflight-cancel">取消</button>
          <button class="btn secondary" id="preflight-mods">打开模组管理</button>
          <button class="btn" id="preflight-go">仍然启动</button>
        </div>
      </div>`;
    mask.addEventListener('click', (e) => {
      if (e.target !== mask) return;
      const r = state.preflightResolve;
      state.preflightResolve = null;
      closeModal();
      if (r) r(false);
    });
    document.body.appendChild(mask);
    const finish = (value) => {
      const r = state.preflightResolve;
      state.preflightResolve = null;
      closeModal();
      if (r) r(value);
    };
    document.getElementById('preflight-cancel').onclick = () => finish(false);
    document.getElementById('preflight-mods').onclick = () => { finish(false); openContentManager(versionId, 'mod'); };
    document.getElementById('preflight-go').onclick = () => finish(true);
  });
}

async function launchSelected() {
  uiDiag(`[ui] 点击启动：selected=${state.selectedInstance || '(空)'} launching=${state.launching}`);
  if (!state.selectedInstance) { toast('请先选择要启动的实例'); uiDiag('[ui] 未选择实例，忽略'); return; }
  // 用户双击、或按钮响应慢时连续点击，都会在这里被拦下；否则会拉起多个游戏进程。
  if (state.launching) { toast('游戏正在启动，请稍候'); uiDiag('[ui] 正在启动中，忽略重复点击'); return; }
  if (state.lastLaunchId === state.selectedInstance && Date.now() - state.lastLaunchAt < 4000) {
    toast('该实例刚刚启动，请稍候再试');
    uiDiag('[ui] 启动冷却中，忽略');
    return;
  }
  // 启动前预检只做提示，不强制拦截；用户可以选择“仍然启动”。
  let preflightOk = true;
  try {
    preflightOk = await confirmPreflight(state.selectedInstance);
  } catch (err) {
    uiDiag(`[ui] 预检流程异常，继续启动：${(err && (err.message || err)) || 'unknown'}`);
    preflightOk = true;
  }
  uiDiag(`[ui] 预检结束，继续=${preflightOk}`);
  if (!preflightOk) { uiDiag('[ui] 已取消启动'); return; }
  state.launching = true;
  const launchBtn = $('#btn-launch-main');
  if (launchBtn) { launchBtn.disabled = true; launchBtn.textContent = '正在启动…'; }
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  const versionId = state.selectedInstance;
  const inst = state.localVersions.find((v) => v.id === versionId);
  const taskId = addTask('启动 ' + (inst ? inst.name : versionId));
  state.lastLaunchTaskId = taskId;
  state.taskChannels.launch = taskId;
  state.provisionChannel = 'launch';
  state.activeTask = taskId;
  updateTask(taskId, 5, '正在校验依赖…', 'running');
  setLaunchProgress(5, '正在校验依赖，缺失文件会自动下载…', true);
  toast('开始启动游戏；缺失依赖会显示在任务进度中', 4200);
  uiDiag(`[ui] 调用 launch_version versionId=${versionId} account=${acc ? acc.id : ''}`);
  state.launchExited = false;
  try {
    // 启动失败要用简明诊断弹窗展示，直接 invoke 避免 call() 先 toast 一大段原始错误。
    const launchRes = await invoke('launch_version', {
      versionId,
      accountId: acc ? acc.id : '',
      options: {},
    });
    uiDiag(`[ui] launch_version 成功返回：${JSON.stringify(launchRes || {})}`);
    state.lastLaunchId = versionId;
    state.lastLaunchAt = Date.now();
    markInstancePlayed(versionId);
    updateTask(taskId, 100, '游戏进程已拉起', 'done');
    delete state.taskChannels.launch;
    state.provisionChannel = '';
    if (launchRes && launchRes.closeLauncher) {
      // 没有服务器在运行：启动器确认游戏已经拉起后自动关闭，由轻量监控程序看护；
      // 游戏异常退出时监控程序会重新打开启动器并送来退出报告，自动弹诊断。
      setLaunchProgress(100, '游戏已拉起，启动器即将关闭并由后台监控', true);
      toast('游戏已启动，启动器将自动关闭；异常退出会自动重新打开并分析日志', 3000);
      setTimeout(() => { invoke('exit_launcher').catch(() => {}); }, 900);
      return;
    }
    // 有服务器在运行：启动器保持打开并由自身继续监控游戏退出。
    // 进程已经拉起，但游戏窗口还要几秒才出现；进度条先停在 100%，
    // 让用户确认“确实启动成功了”，稍后再收起。
    setLaunchProgress(100, '游戏进程已拉起，正在等待游戏窗口…', true);
    setTimeout(() => {
      if (!state.launching) setLaunchProgress(100, '游戏已启动', false);
    }, 4000);
    // 推迟一点再提示“已启动”：如果游戏拉起后立刻崩溃，game-exit 诊断弹窗会接管，
    // 这里不再弹一条和失败弹窗矛盾的“游戏已启动”。
    setTimeout(() => { if (!state.launchExited) toast('游戏已启动'); }, 1200);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '启动失败';
    uiDiag(`[ui] launch_version 返回错误：${msg}`);
    let diag = null;
    try {
      diag = await invoke('diagnose_launch_error', { versionId, message: msg });
      uiDiag(`[ui] 启动失败诊断：${(diag && diag.rule) || '(空)'}`);
    } catch (e2) {
      uiDiag(`[ui] diagnose_launch_error 失败：${(e2 && (e2.message || e2)) || 'unknown'}`);
    }
    if (!diag || !diag.summary) {
      const shortMsg = (msg.split('\n').map((x) => x.trim()).find(Boolean) || '启动失败');
      diag = {
        summary: shortMsg.length > 160 ? shortMsg.slice(0, 160) + '…' : shortMsg,
        severity: 'error',
        rule: 'launch-rejected',
        evidence: [msg],
        suggestions: ['打开实例设置检查 Java 路径和内存设置。', '到「下载」页重新校验 / 安装该版本；如果仍然失败，点左侧「启动诊断」把日志发给开发者。'],
      };
    }
    delete state.taskChannels.launch;
    state.provisionChannel = '';
    updateTask(taskId, 0, diag.summary, 'failed');
    // 收起进度条，让用户专注看诊断弹窗，而不是盯着一条红色原始报错。
    setLaunchProgress(0, '启动失败，请看问题提示', false);
    showLaunchDiagnosis({ versionId, code: null, title: '启动失败 · 问题在哪', diagnosis: diag });
  } finally {
    state.activeTask = null;
    // 保留一小段冷却，覆盖“启动请求返回后用户立刻又点一次”的情况。
    setTimeout(() => {
      state.launching = false;
      const btn = $('#btn-launch-main');
      if (btn) { btn.disabled = false; btn.textContent = '▶ 启动游戏'; }
    }, 1500);
  }
}

/* ---------------- 联机 ---------------- */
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
            <h2>联机</h2>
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

      <section class="card" id="lan-server-card" style="padding:14px 16px;">
        <div style="display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;">
          <div>
            <div class="panel-title" style="font-size:15px;">服务器管理</div>
            <div class="muted" style="margin-top:4px;">独立服务器与 P2P 联机互不影响；可在这里查看状态、启动/停止，或进入完整控制台。</div>
          </div>
          <button class="btn secondary btn-sm" data-lan-action="server-page" id="lan-server-open">打开服务器页</button>
        </div>
        <div id="lan-server-list" style="margin-top:10px;">
          <div class="muted">正在读取服务器列表…</div>
        </div>
      </section>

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
        <span>联机内核：Terracotta | 陶瓦联机 v0.4.2（AGPL-3.0，未修改的独立进程） · EasyTier。</span>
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
    else if (action === 'server-page') { state.serverSelected = state.servers[0]?.id || ''; state.serverLoaded = false; switchView('server'); }
    else if (action === 'project') call('lan_open_project_page').catch(() => {});
  });

  paintLan();
  refreshLanServers();
  if (state.lan.runtime) {
    refreshLanState().then(startLanPolling);
  } else {
    ensureLanCore();
  }
}

async function refreshLanServers() {
  const box = document.getElementById('lan-server-list');
  if (!box) return;
  let servers = state.servers || [];
  try {
    servers = (await call('list_servers')) || [];
    state.servers = servers;
    state.serverLoaded = true;
  } catch (err) {
    if (box.isConnected) box.innerHTML = `<div class="muted" style="color:#f0a35e;">读取服务器列表失败：${esc(typeof err === 'string' ? err : (err && err.message) || err)}</div>`;
    return;
  }
  if (!box.isConnected) return;
  if (!servers.length) {
    box.innerHTML = '<div class="muted">还没有服务器。进入服务器页可以新建原版、Paper 或 Fabric 服务端，建好后会显示在这里。</div>';
    return;
  }
  box.innerHTML = servers.map((s) => {
    const status = s.status || {};
    const running = !!status.running;
    const dot = running ? (status.ready ? 'online' : 'starting') : 'stopped';
    return `
      <div class="mgr-row" style="align-items:center;gap:10px;">
        <div class="mgr-info" style="min-width:0;">
          <div class="instance-name" style="font-size:13px;display:flex;align-items:center;gap:8px;">
            <span class="server-dot ${dot}"></span>${esc(s.name)}
          </div>
          <div class="muted">${esc(s.mc_version)} · ${esc(serverLoaderLabel(s.loader))} · 端口 ${esc(s.port)} · ${esc(serverStatusText(status))}</div>
        </div>
        <div class="mgr-actions">
          ${running
            ? `<button class="btn secondary btn-sm" data-lan-server-stop="${esc(s.id)}">停止</button>`
            : `<button class="btn secondary btn-sm" data-lan-server-start="${esc(s.id)}">启动</button>`}
          <button class="btn secondary btn-sm" data-lan-server-manage="${esc(s.id)}">管理</button>
        </div>
      </div>`;
  }).join('');
  box.querySelectorAll('[data-lan-server-manage]').forEach((btn) => {
    btn.onclick = () => {
      state.serverSelected = btn.dataset.lanServerManage;
      state.serverLoaded = false;
      switchView('server');
    };
  });
  box.querySelectorAll('[data-lan-server-start]').forEach((btn) => {
    btn.onclick = async () => {
      btn.disabled = true;
      btn.textContent = '启动中…';
      try {
        await call('start_server', { id: btn.dataset.lanServerStart });
        toast('服务器正在启动，进入服务器页可看控制台');
      } catch (err) {
        toast(typeof err === 'string' ? err : (err && err.message) || '启动失败', 9000);
      }
      refreshLanServers();
    };
  });
  box.querySelectorAll('[data-lan-server-stop]').forEach((btn) => {
    btn.onclick = async () => {
      btn.disabled = true;
      btn.textContent = '停止中…';
      try {
        await call('stop_server', { id: btn.dataset.lanServerStop });
        toast('已发送停止命令');
      } catch (err) {
        toast(typeof err === 'string' ? err : (err && err.message) || '停止失败', 9000);
      }
      refreshLanServers();
    };
  });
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
    if (!state.lan.starting && state.lan.error.startsWith('联机内核没有响应')) {
      state.lan.error = '';
    }
  } catch (err) {
    state.lan.failures += 1;
    if (state.lan.failures >= 3) {
      state.lan.error = `联机内核没有响应：${lanErrText(err)}`;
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
// 分类顺序与 HMCL 的下载页一致：游戏、整合包、模组、资源包、光影、世界。
// 加载器不再是单独分类，而是在“游戏下载”的安装向导里选择。
const DL_CATEGORIES = [
  { key: 'game', label: '游戏下载' },
  { key: 'modpack', label: '整合包下载' },
  { key: 'mod', label: '模组下载' },
  { key: 'resourcepack', label: '资源包下载' },
  { key: 'shader', label: '光影下载' },
  { key: 'world', label: '世界下载' },
  { key: 'url', label: '网址下载' },
];

function bindDownloadCatButtons(view) {
  view.querySelectorAll('.cat-btn').forEach((b) => {
    b.addEventListener('click', () => {
      state.dlCategory = b.dataset.cat;
      state.entries = [];
      state.dlSelected.clear();
      // Modrinth 没有世界分类，切到世界时自动改用 CurseForge。
      if (state.dlCategory === 'world') state.dlSource = 'curseforge';
      renderDownload(view);
      // “网址下载”面板不查询平台 API。
      if (state.dlCategory !== 'url') loadDownloadEntries();
    });
  });
}

function renderDownload(view) {
  const catBtns = DL_CATEGORIES.map((c) =>
    `<button class="cat-btn ${state.dlCategory === c.key ? 'active' : ''}" data-cat="${c.key}">${c.label}</button>`
  ).join('');

  // “网址下载”不是搜索分类：提供一个输入框，下载任意直链的整合包并安装。
  if (state.dlCategory === 'url') {
    view.innerHTML = `
      <div class="dl-layout">
        <aside class="dl-cats">${catBtns}</aside>
        <section class="dl-main card">
          <div class="detail-title" style="margin-bottom:4px;">从自定义网址下载整合包</div>
          <div class="dim" style="margin-bottom:10px;">粘贴整合包文件的下载直链（http / https），启动器会把整合包下载到本地、解析清单，确认版本与加载器后创建实例。</div>
          <div class="search-row">
            <input type="text" id="url-pack-input" placeholder="https://example.com/pack.mrpack 或 .zip" autocomplete="off" spellcheck="false" />
            <button class="btn" id="url-pack-go" style="width:auto;">下载并检查</button>
          </div>
          <div class="dim" id="url-pack-error" style="color:#ff8d8d;min-height:18px;margin-top:4px;"></div>
          <div class="mgr-list" style="margin-top:6px;">
            <div class="mgr-row"><div class="mgr-info"><div class="instance-name">支持的格式</div><div class="muted">Modrinth .mrpack · CurseForge .zip · MultiMC / Prism / HMCL 导出的 .zip 整合包</div></div></div>
            <div class="mgr-row"><div class="mgr-info"><div class="instance-name">注意事项</div><div class="muted">需要填写文件的下载直链；论坛帖子、网盘分享页等网页地址无法直接下载，也不支持需要登录才能下载的链接。</div></div></div>
          </div>
        </section>
      </div>`;
    bindDownloadCatButtons(view);
    const input = $('#url-pack-input');
    const err = $('#url-pack-error');
    const submit = () => startUrlModpackFetch(input.value, err);
    $('#url-pack-go').onclick = submit;
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
    input.addEventListener('input', () => { err.textContent = ''; });
    return;
  }

  view.innerHTML = `
    <div class="dl-layout">
      <aside class="dl-cats">${catBtns}</aside>
      <section class="dl-main card">
        <div class="search-row">
          <input type="text" id="dl-search" placeholder="搜索…" />
          <select id="dl-version-filter" title="游戏版本筛选（默认跟随当前实例）">
            <option value="">全部版本</option>
          </select>
          <select id="dl-source">
            <option value="modrinth" ${state.dlSource === 'modrinth' ? 'selected' : ''}>Modrinth</option>
            <option value="curseforge" ${state.dlSource === 'curseforge' ? 'selected' : ''}>CurseForge</option>
          </select>
          <select id="dl-loader" title="加载器（默认跟随当前实例）">
            <option value="">全部加载器</option>
            ${['Fabric', 'Forge', 'NeoForge', 'Quilt', 'LiteLoader', 'OptiFine'].map((l) => `<option value="${l}" ${state.dlLoader === l ? 'selected' : ''}>${l}</option>`).join('')}
          </select>
          <select id="dl-sort" title="排序">
            <option value="relevance" ${state.dlSort === 'relevance' ? 'selected' : ''}>相关度</option>
            <option value="downloads" ${state.dlSort === 'downloads' ? 'selected' : ''}>下载量</option>
            <option value="newest" ${state.dlSort === 'newest' ? 'selected' : ''}>最新发布</option>
            <option value="updated" ${state.dlSort === 'updated' ? 'selected' : ''}>最近更新</option>
          </select>
          <select id="dl-type">
            <option value="">全部类型</option>
            <option value="release">正式版</option>
            <option value="snapshot">快照版</option>
          </select>
          <button class="btn" id="dl-search-btn" style="width:auto;">搜索</button>
        </div>
        <div class="dl-select-bar hidden" id="dl-select-bar">
          <label class="dl-select-all"><input type="checkbox" id="dl-select-all" /> 全选本页</label>
          <span id="dl-select-count">已选 0 项</span>
          <span class="dim">批量安装会共用前置；重复文件只下载一次</span>
          <button class="btn btn-sm" id="dl-batch-install" disabled>批量安装</button>
          <button class="btn secondary btn-sm" id="dl-select-clear">清空</button>
        </div>
        <div class="entry-list" id="dl-list"></div>
      </section>
    </div>`;

  bindDownloadCatButtons(view);
  $('#dl-source').onchange = () => {
    state.dlSource = $('#dl-source').value;
    loadDownloadEntries();
  };
  $('#dl-search-btn').onclick = loadDownloadEntries;
  $('#dl-search').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') loadDownloadEntries();
  });
  const loaderSel = $('#dl-loader');
  const sortSel = $('#dl-sort');
  // 加载器只对模组 / 整合包有意义；资源包、光影、世界不需要选加载器。
  const showLoader = state.dlCategory === 'mod' || state.dlCategory === 'modpack';
  if (loaderSel) loaderSel.style.display = showLoader ? '' : 'none';
  if (sortSel) sortSel.style.display = state.dlCategory === 'game' ? 'none' : '';
  if (loaderSel) {
    loaderSel.onchange = () => {
      state.dlLoader = loaderSel.value;
      loadDownloadEntries();
    };
  }
  if (sortSel) {
    sortSel.onchange = () => {
      state.dlSort = sortSel.value;
      loadDownloadEntries();
    };
  }
  // 游戏分类不涉及内容来源；正式版 / 快照下拉只对游戏版本有意义。
  const sourceSel = $('#dl-source');
  if (state.dlCategory === 'game') sourceSel.style.display = 'none';
  const typeSel = $('#dl-type');
  if (state.dlCategory !== 'game') typeSel.style.display = 'none';
  // 内容分类提供游戏版本筛选，行为对齐 HMCL 搜索栏里的“游戏版本”字段；
  // 默认带出当前实例的 MC 版本，用户清空后显示全部。
  const versionFilter = $('#dl-version-filter');
  if (versionFilter) {
    const current = state.localVersions.find((v) => v.id === state.selectedInstance);
    // 外部实例的 mc_version 可能被写成实例 ID（例如 1.20.1-Forge），
    // 这种值一旦带进搜索就会什么都搜不到。
    const validMc = isValidMcVersion;
    if (state.dlVersionInstance !== (state.selectedInstance || '')) {
      state.dlVersionInstance = state.selectedInstance || '';
      state.dlVersionTouched = false;
      state.dlMcVersion = current && validMc(current.mc_version) ? String(current.mc_version).trim() : '';
      state.dlLoader = (current && current.loader && current.loader !== 'Vanilla') ? current.loader : '';
      state.dlLoaderInstance = state.selectedInstance || '';
    }
    if (!validMc(state.dlMcVersion)) state.dlMcVersion = '';
    // 先用本机版本占位，随后异步补全 Mojang 的正式版清单。用下拉框而不是
    // 文本输入，避免用户把实例名或随手输入的字符串当成游戏版本。
    const localOptions = [];
    const seenLocal = new Set();
    for (const v of state.localVersions || []) {
      const mc = String(v.mc_version || '').trim();
      if (validMc(mc) && !seenLocal.has(mc)) { seenLocal.add(mc); localOptions.push(mc); }
    }
    const fillVersionSelect = (all) => {
      if (!document.body.contains(versionFilter)) return;
      const selected = state.dlMcVersion;
      const values = [];
      const seen = new Set();
      const add = (v) => {
        const mc = String(v || '').trim();
        if (!validMc(mc) || seen.has(mc)) return;
        seen.add(mc); values.push(mc);
      };
      add(selected);
      localOptions.forEach(add);
      (all || []).forEach(add);
      versionFilter.innerHTML = '<option value="">全部版本</option>' +
        values.map((v) => `<option value="${esc(v)}">${esc(v)}</option>`).join('');
      versionFilter.value = values.includes(selected) ? selected : '';
      if (versionFilter.value !== state.dlMcVersion) state.dlMcVersion = versionFilter.value;
    };
    fillVersionSelect([]);
    call('get_manifest').then((list) => {
      const releases = (list || [])
        .filter((v) => v && v.version_type === 'release')
        .map((v) => v.id);
      fillVersionSelect(releases);
    }).catch(() => {});
    if (loaderSel) loaderSel.value = state.dlLoader || '';
    versionFilter.onchange = () => {
      state.dlVersionTouched = true;
      state.dlMcVersion = versionFilter.value;
      loadDownloadEntries();
    };
    versionFilter.style.display = state.dlCategory === 'game' ? 'none' : '';
  }
  const searchInput = $('#dl-search');
  const labels = {
    game: '搜索游戏版本…', modpack: '搜索整合包…', mod: '搜索模组…',
    shader: '搜索光影…', resourcepack: '搜索资源包…', world: '搜索世界/存档…',
  };
  searchInput.placeholder = labels[state.dlCategory] || '搜索…';
  const selectAll = $('#dl-select-all');
  if (selectAll) {
    selectAll.onchange = () => {
      if (state.dlCategory === 'game') return;
      state.dlSelected.clear();
      if (selectAll.checked) {
        for (const e of state.entries) {
          if (e.project_id) state.dlSelected.add(e.project_id);
        }
      }
      renderEntryList($('#dl-list'));
      syncDlSelectionUi();
    };
  }
  const clearSel = $('#dl-select-clear');
  if (clearSel) {
    clearSel.onclick = () => {
      state.dlSelected.clear();
      renderEntryList($('#dl-list'));
      syncDlSelectionUi();
    };
  }
  const batchBtn = $('#dl-batch-install');
  if (batchBtn) batchBtn.onclick = batchInstallSelected;
  loadDownloadEntries();
}

/* 常见中文叫法映射到英文搜索词。平台 API 对中文命中很差，
   这里只处理几个高频别名，不做完整翻译词典。 */
const CONTENT_QUERY_ALIASES = [
  [/小地图/g, 'minimap'],
  [/背包/g, 'inventory'],
  [/机械动力/g, 'create'],
  [/钠离子|钠/g, 'sodium'],
  [/锂/g, 'lithium'],
  [/苹果皮/g, 'apple skin'],
  [/优化/g, 'optimization'],
  [/光影/g, 'shader'],
  [/模组菜单/g, 'mod menu'],
];

function localizeContentQuery(query) {
  let out = String(query || '').trim();
  for (const [pattern, replacement] of CONTENT_QUERY_ALIASES) {
    out = out.replace(pattern, replacement);
  }
  return out.trim();
}

async function loadDownloadEntries() {
  const list = $('#dl-list');
  if (!list) return;
  state.dlSelected.clear();
  syncDlSelectionUi();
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
      const kw = localizeContentQuery($('#dl-search').value);
      const mcVersion = (state.dlMcVersion || '').trim();
      state.entries = await call('search_content', {
        kind: state.dlCategory,
        query: kw,
        loader: state.dlLoader || '',
        source: state.dlSource,
        mcVersion,
        sort: state.dlSort || 'relevance',
        requestKey: 'download-page',
      });
    }
    renderEntryList(list);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '加载失败，请稍后重试';
    if (msg.includes('搜索已取消')) return;
    list.innerHTML = `<div class="muted">${esc(msg)}</div>`;
  }
  state.loading = false;
}

function formatDownloadCount(value) {
  const n = Number(value || 0);
  if (!n) return '';
  if (n >= 100000000) return `${(n / 100000000).toFixed(1)} 亿`;
  if (n >= 10000) return `${(n / 10000).toFixed(1)} 万`;
  return String(n);
}

function renderEntryList(list) {
  if (!state.entries.length) {
    list.innerHTML = `<div class="muted">没有匹配的条目。</div>`;
    return;
  }
  const contentKind = ['mod', 'modpack', 'shader', 'resourcepack', 'world'].includes(state.dlCategory);
  list.innerHTML = state.entries.map((e) => {
    const isGame = state.dlCategory === 'game';
    const title = esc(isGame ? (e.id || e.title) : (e.title || e.project_id));
    const icon = e.icon_url
      ? `<img class="entry-icon" data-icon="${esc(e.icon_url)}" alt="" loading="lazy" />`
      : '<div class="cube"></div>';
    let action = '';
    if (isGame) {
      const sameMc = state.localVersions.filter((v) => v.mc_version === e.id);
      const installed = sameMc.length > 0;
      const exact = sameMc.some((v) => v.id === e.id);
      const hint = installed
        ? (exact ? '已有同版本实例；新建会在独立目录再装一份，不会覆盖现有实例' : `已有 MC ${e.id} 的实例；新建会在独立目录再装一份，不会共用存档和模组`)
        : '下载到新的独立实例目录';
      action = `<div style="display:flex;align-items:center;gap:8px;">
        ${installed ? `<span class="entry-tag installed" title="${esc(hint)}">已有实例</span>` : ''}
        <button class="btn secondary" style="width:auto;" data-dl="${esc(e.id)}" title="${esc(hint)}">${installed ? '新建副本' : '下载'}</button>
      </div>`;
    } else if (contentKind && e.project_id) {
      action = `<button class="btn secondary" style="width:auto;" data-content="${esc(e.project_id)}">下载</button>`;
    }
    if (isGame) {
      const sub = esc(e.mc_version || e.entry_sub || e.release_time || '');
      const tag = esc(e.version_type || '');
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
    }

    const summary = esc((e.summary || '').slice(0, 150));
    const downloads = formatDownloadCount(e.downloads);
    const author = esc(e.author || '');
    const meta = [downloads ? `下载 ${downloads}` : '', author ? `作者 ${author}` : '', e.updated ? `更新 ${String(e.updated).slice(0, 10)}` : '']
      .filter(Boolean)
      .join(' · ');
    const versions = (e.game_versions || []).slice(0, 4).join(' / ');
    const loaders = (e.loaders || []).slice(0, 4).join(' / ');
    const support = [versions ? `MC ${versions}` : '', loaders || ''].filter(Boolean).join(' · ');
    const compatBadge = (e.compatible === false && (state.dlMcVersion || state.dlLoader))
      ? '<span class="entry-tag warn">可能不兼容</span>'
      : '';
    const picked = contentKind && e.project_id && state.dlSelected.has(e.project_id);
    const pick = contentKind && e.project_id
      ? `<input type="checkbox" class="entry-check" data-pick="${esc(e.project_id)}" ${picked ? 'checked' : ''} aria-label="选择 ${title}" />`
      : '';
    return `
      <div class="entry entry-rich ${picked ? 'selected' : ''}" data-row="${esc(e.project_id || '')}">
        ${pick}
        ${icon}
        <div class="entry-main">
          <div class="entry-title">${title}${compatBadge}</div>
          ${summary ? `<div class="entry-sub entry-desc">${summary}</div>` : ''}
          <div class="entry-sub">${meta || (e.kind ? esc(e.kind) : '')}</div>
          ${support ? `<div class="entry-support">${esc(support)}</div>` : ''}
        </div>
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
    // 和 HMCL 一样，先进入安装向导选加载器，而不是直接闷头下原版。
    btn.onclick = () => openGameInstallDialog(btn.dataset.dl, btn);
  });

  list.querySelectorAll('[data-content]').forEach((btn) => {
    btn.onclick = () => {
      const entry = state.entries.find((e) => e.project_id === btn.dataset.content);
      if (entry) openContentVersions(entry, btn);
    };
  });

  list.querySelectorAll('[data-pick]').forEach((cb) => {
    cb.onchange = () => {
      if (cb.checked) state.dlSelected.add(cb.dataset.pick);
      else state.dlSelected.delete(cb.dataset.pick);
      const row = cb.closest('.entry');
      if (row) row.classList.toggle('selected', cb.checked);
      syncDlSelectionUi();
    };
  });
  syncDlSelectionUi();
}

function syncDlSelectionUi() {
  const bar = $('#dl-select-bar');
  if (!bar) return;
  const selectable = state.dlCategory === 'game' ? [] : state.entries.filter((e) => e.project_id);
  const count = selectable.filter((e) => state.dlSelected.has(e.project_id)).length;
  bar.classList.toggle('hidden', state.dlCategory === 'game' || !selectable.length);
  const countEl = $('#dl-select-count');
  if (countEl) countEl.textContent = `已选 ${count} 项`;
  const all = $('#dl-select-all');
  if (all) {
    all.checked = selectable.length > 0 && count === selectable.length;
    all.indeterminate = count > 0 && count < selectable.length;
  }
  const btn = $('#dl-batch-install');
  if (btn) {
    btn.disabled = count === 0 || state.dlBatchBusy;
    btn.textContent = state.dlBatchBusy ? '解析中…' : '批量安装';
  }
}

function batchSummary(results) {
  const files = new Map();
  const conflicts = [];
  let totalSize = 0;
  let blocked = false;
  for (const result of results) {
    if (!result.plan) continue;
    if (result.plan.blocked) blocked = true;
    const items = [result.plan.main, ...(result.plan.dependencies || [])].filter(Boolean);
    for (const it of items) {
      const key = it.projectId || it.fileName;
      const prev = files.get(key);
      if (prev && prev.versionId && it.versionId && prev.versionId !== it.versionId) {
        conflicts.push(`「${it.fileName}」在不同条目中需要 ${prev.versionId} 与 ${it.versionId} 两个版本`);
        blocked = true;
        continue;
      }
      if (!prev) {
        files.set(key, { ...it, owners: [result.entry.title || result.entry.project_id] });
        if (!it.installed) totalSize += Number(it.size) || 0;
      } else if (!prev.owners.includes(result.entry.title || result.entry.project_id)) {
        prev.owners.push(result.entry.title || result.entry.project_id);
      }
    }
  }
  return {
    files: [...files.values()],
    conflicts,
    blocked,
    totalSize,
    fileCount: [...files.values()].filter((it) => !it.installed).length,
  };
}

async function batchInstallSelected() {
  if (state.dlBatchBusy) return;
  const kind = state.dlCategory;
  const isModpack = kind === 'modpack';
  const entries = state.entries.filter((e) => e.project_id && state.dlSelected.has(e.project_id));
  if (!entries.length) return;
  const inst = isModpack ? null : state.localVersions.find((v) => v.id === state.selectedInstance);
  if (!isModpack && !inst) {
    toast('批量安装前请先在启动页选择一个实例', 6000);
    return;
  }
  const source = state.dlSource;
  const btn = $('#dl-batch-install');
  state.dlBatchBusy = true;
  syncDlSelectionUi();
  const results = [];
  const errors = [];
  try {
    for (let i = 0; i < entries.length; i += 1) {
      const entry = entries[i];
      if (btn) btn.textContent = `解析 ${i + 1}/${entries.length}…`;
      await new Promise((resolve) => setTimeout(resolve, 0));
      try {
        const versions = await call('content_versions', {
          projectId: entry.project_id,
          source,
          kind,
          mcVersion: isModpack || !inst || !isValidMcVersion(inst.mc_version) ? '' : (inst.mc_version || ''),
          loader: isModpack || !inst ? '' : (inst.loader || ''),
        });
        if (!versions.length) throw new Error('没有可下载的版本');
        const version = versions.find((v) => v.compatible) || versions[0];
        if (isModpack) {
          results.push({ entry, version, kind, plan: null, compatible: true });
          continue;
        }
        const plan = await call('plan_content_install', {
          projectId: entry.project_id,
          versionId: version.version_id,
          kind,
          source,
          instanceId: inst.id,
        });
        results.push({ entry, version, kind, plan, compatible: version.compatible !== false });
      } catch (err) {
        const msg = typeof err === 'string' ? err : (err && err.message) || '解析失败';
        errors.push(`${entry.title || entry.project_id}：${msg}`);
      }
    }
  } finally {
    state.dlBatchBusy = false;
    if (btn) {
      btn.disabled = false;
      btn.textContent = '批量安装';
    }
  }
  if (!results.length) {
    syncDlSelectionUi();
    toast(errors[0] || '没有可安装的条目', 9000);
    return;
  }
  showBatchInstallPlan(results, errors, { inst, source, isModpack });
  syncDlSelectionUi();
}

function showBatchInstallPlan(results, errors, context) {
  const summary = batchSummary(results);
  const sourceLabel = context.source === 'curseforge' ? 'CurseForge' : 'Modrinth';
  const rows = results.map((r) => {
    const title = esc(r.entry.title || r.entry.project_id);
    const plan = r.plan;
    const items = plan ? [plan.main, ...(plan.dependencies || [])].filter(Boolean) : [];
    const need = items.filter((it) => !it.installed);
    const detail = plan
      ? `${need.length} 个文件 · ${formatBytes(need.reduce((sum, it) => sum + (Number(it.size) || 0), 0))}${plan.targetDir ? ` · ${esc(plan.targetDir)}` : ''}`
      : '整合包会新建一个实例，自动安装游戏、加载器和清单文件';
    const compat = r.compatible === false ? '<span class="entry-tag warn">可能不兼容</span>' : '';
    const blocked = plan && plan.blocked ? `<div class="dim" style="color:#ff8d8d;">${esc((plan.conflicts || []).join('；') || '存在冲突')}</div>` : '';
    return `
      <div class="mgr-row" style="align-items:flex-start;">
        <div class="mgr-info" style="min-width:0;">
          <div class="instance-name" style="font-size:13px;">${title} ${compat} <span class="dim">${esc(r.version.name || r.version.version_id || '')}</span></div>
          <div class="muted">${detail}</div>
          ${blocked}
        </div>
      </div>`;
  }).join('');
  const errorHtml = errors.length
    ? `<div class="dim" style="color:#f0a35e;margin-top:8px;">以下条目解析失败，将跳过：<br>${errors.map(esc).join('<br>')}</div>`
    : '';
  const conflictHtml = summary.conflicts.length
    ? `<div class="dim" style="color:#ff8d8d;margin-top:8px;">${summary.conflicts.map(esc).join('<br>')}</div>`
    : '';
  const target = context.isModpack
    ? '目标：每个整合包新建实例'
    : `目标实例：<b>${esc(context.inst.name)}</b>（MC ${esc(context.inst.mc_version)} · ${esc(context.inst.loader)}）`;
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(760px,94vw);max-height:86vh;overflow:auto;">
      <div class="modal-title">批量安装 · ${results.length} 项</div>
      <div class="modal-body">
        <div class="dim" style="margin-bottom:8px;">${target} · 来源：${sourceLabel}</div>
        <div class="dim" style="margin-bottom:8px;">
          ${context.isModpack
            ? `将依次安装 ${results.length} 个整合包，每个整合包会新建一个实例。`
            : `合并后共 ${summary.fileCount} 个文件待下载，约 ${formatBytes(summary.totalSize)}；相同前置和已存在文件不会重复下载。`}
        </div>
        ${conflictHtml}
        <div class="mgr-list">${rows}</div>
        ${errorHtml}
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="batch-cancel">取消</button>
        <button class="btn" id="batch-confirm" ${summary.blocked ? 'disabled' : ''}>${summary.blocked ? '存在冲突，无法批量安装' : `确认安装 ${results.length} 项`}</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  mask.querySelector('#batch-cancel').onclick = closeModal;
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  mask.querySelector('#batch-confirm').onclick = () => {
    if (summary.blocked) return;
    closeModal();
    let queued = 0;
    for (const r of results) {
      const isPack = r.kind === 'modpack';
      const job = isPack
        ? { type: 'modpack_install', projectId: r.entry.project_id, versionId: r.version.version_id, source: context.source }
        : { type: 'content_install', projectId: r.entry.project_id, versionId: r.version.version_id, kind: r.kind, source: context.source, instanceId: context.inst.id };
      enqueueTask(
        `${isPack ? '安装整合包' : `下载${contentKindLabel(r.kind)}`} ${r.entry.title || r.entry.project_id}`,
        isPack ? 'modpack' : 'content',
        '批量任务，等待前一个完成…',
        job,
      );
      queued += 1;
    }
    state.dlSelected.clear();
    syncDlSelectionUi();
    toast(`已加入 ${queued} 个安装任务，可在任务页查看进度`, 6000);
  };
}

// 把“下载到本地”的默认文件名和系统保存对话框集中在这里：
// 用户点击按钮后再选保存到哪个文件夹、叫什么文件名，不再去设置页预先改下载目录。
function localSaveExtension(kind, fileName) {
  const m = String(fileName || '').match(/\.([a-z0-9]{1,8})$/i);
  if (m) return m[1].toLowerCase();
  if (kind === 'mod') return 'jar';
  if (kind === 'modpack') return 'mrpack';
  return 'zip';
}

function defaultContentFileName(kind, version, title) {
  const given = version && version.file_name ? String(version.file_name).trim() : '';
  const raw = given || `${title || (version && version.version_id) || 'content'}.${localSaveExtension(kind, '')}`;
  return raw.replace(/[\\/:*?"<>|]/g, '_').slice(0, 120) || 'content';
}

async function pickLocalSavePath({ title, defaultName, kind }) {
  const ext = localSaveExtension(kind, defaultName);
  const label = kind === 'mod' ? '模组文件' : kind === 'modpack' ? '整合包文件' : '压缩包';
  try {
    const selected = await invoke('plugin:dialog|save', {
      options: {
        title: title || '保存到本地',
        defaultPath: defaultName,
        filters: [{ name: label, extensions: [ext] }],
      },
    });
    if (typeof selected === 'string') return selected.trim();
    if (selected && typeof selected === 'object') return String(selected.path || selected.filePath || '').trim();
    return '';
  } catch (err) {
    const manual = window.prompt('无法打开保存对话框，请填写保存文件的完整路径：', defaultName);
    return manual ? manual.trim() : '';
  }
}

// 选择版本并安装。模组/资源包安装到当前选中实例；整合包不要求先选实例，
// 由后端解析 MC 版本与加载器并自动创建新实例（参考 HMCL 的整合包安装流程）。
async function openContentVersions(entry, trigger) {
  const kind = entry.kind || state.dlCategory;
  const isModpack = kind === 'modpack';
  const source = state.dlSource;
  let inst = null;
  if (!isModpack) {
    const instanceId = state.selectedInstance;
    // 没选实例也允许打开：此时只能“下载到本地”，不会强行安装到某个实例。
    if (instanceId) {
      inst = state.localVersions.find((v) => v.id === instanceId) || null;
    }
  }

  trigger.disabled = true;
  trigger.textContent = '读取版本…';
  let versions = [];
  try {
    // 整合包不按当前实例过滤：每个整合包版本自己声明 MC 版本和加载器。
    versions = await call('content_versions', {
      projectId: entry.project_id,
      source,
      kind,
      mcVersion: isModpack || !inst || !isValidMcVersion(inst.mc_version) ? '' : (inst.mc_version || ''),
      // Vanilla 实例没有模组加载器，不能把 "Vanilla" 当成加载器去筛模组版本，
      // 否则所有版本都会被判成不兼容、兼容版本也不会排到前面。
      loader: isModpack || !inst || inst.loader === 'Vanilla' ? '' : (inst.loader || ''),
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
  // 服务器目标：只有 Fabric / Forge / NeoForge / Quilt 服务端能读 mods。
  let serverTargets = [];
  if (kind === 'mod') {
    try {
      const list = await call('list_servers');
      state.servers = list || state.servers || [];
      serverTargets = (list || []).filter((s) => ['fabric', 'forge', 'neoforge', 'quilt'].includes(String(s.loader || '').toLowerCase()));
    } catch (_) {
      serverTargets = [];
    }
  }
  // 模组统一用“安装目标”下拉框选择实例 / 服务器 / 仅本地，避免一排按钮里
  // 点错服务端。模组版本可能同时声明多个 MC 版本和多个加载器，必须按列表
  // 逐项判断，不能拿整串 "1.20.1, 1.20.2" 去和服务端的 "1.20.1" 比较。
  const splitList = (value) => String(value || '')
    .split(/[,，\s]+/)
    .map((x) => x.trim())
    .filter(Boolean);
  const serverCompat = (v, s) => {
    const mcList = splitList(v.mc_version);
    const loaderList = splitList(v.loader);
    const mcOk = !mcList.length || !s.mc_version || mcList.includes(String(s.mc_version).trim());
    const loaderOk = !loaderList.length || !s.loader
      || loaderList.some((l) => l.toLowerCase() === String(s.loader).toLowerCase());
    return { ok: mcOk && loaderOk, mcOk, loaderOk };
  };
  const defaultTarget = inst ? 'instance' : (serverTargets.length ? `server:${serverTargets[0].id}` : 'local');
  const targetOptions = [];
  if (inst) {
    targetOptions.push(`<option value="instance">实例：${esc(inst.name)}（MC ${esc(inst.mc_version)} · ${esc(inst.loader)}）</option>`);
  }
  for (const s of serverTargets) {
    targetOptions.push(`<option value="server:${esc(s.id)}">服务器：${esc(s.name)}（MC ${esc(s.mc_version)} · ${esc(s.loader)}）</option>`);
  }
  targetOptions.push('<option value="local">仅下载到本地</option>');
  const showTargetSelect = kind === 'mod' && (!!inst || serverTargets.length > 0);

  // 版本列表先按“当前实例兼容 / 任一服务器兼容”排序，再截断。否则像 AppleSkin
  // 这类版本很多的模组，1.20.1 的兼容版本会排到 60 条之后，界面提示“有 1 个匹配”
  // 却根本看不到那一行。
  const targetRank = (v) => {
    let rank = 0;
    if (inst && v.compatible) rank += 2;
    if (serverTargets.some((s) => serverCompat(v, s).ok)) rank += 1;
    return rank;
  };
  const orderedVersions = versions.slice().sort((a, b) => targetRank(b) - targetRank(a));
  const compatible = orderedVersions.filter((v) => v.compatible).length;
  // 整合包版本不截断，避免热门整合包较早的 MC 版本（如 1.20.1）被隐藏。
  const visibleVersions = isModpack ? orderedVersions.slice(0, 200) : orderedVersions.slice(0, 60);

  const versionRows = visibleVersions.map((v) => {
    const date = (v.date || '').slice(0, 10);
    const details = [v.mc_version, v.loader].filter(Boolean).map(esc).join(' · ');
    const badge = isModpack
      ? '<span class="badge-ext">自动安装</span>'
      : !inst
        ? '<span class="badge-ext">可下载到本地</span>'
        : (v.compatible ? '<span class="badge-ext">匹配当前实例</span>' : '<span class="dim">可能不兼容</span>');
    let installBtn = '';
    if (isModpack) {
      installBtn = `<button class="btn btn-sm" data-dl-version="${esc(v.version_id)}">安装整合包</button>`;
    } else if (inst) {
      installBtn = `<button class="btn ${v.compatible ? '' : 'secondary'} btn-sm" data-dl-version="${esc(v.version_id)}">安装到实例</button>`;
    } else if (serverTargets.length) {
      installBtn = `<button class="btn secondary btn-sm" data-dl-version="${esc(v.version_id)}">安装</button>`;
    }
    return `
      <div class="mgr-row" style="align-items:flex-start;" data-content-row="${esc(v.version_id)}">
        <div class="mgr-info" style="min-width:0;">
          <div class="instance-name" style="font-size:13px;">${esc(v.name || v.file_name)} ${releaseBadge(v.release_type)}</div>
          <div class="muted">${details || '版本信息未标注'}${date ? ` · ${esc(date)}` : ''}</div>
          ${dependencySummary(v, kind)}
          <div class="dim path-line" title="${esc(v.file_name)}">${esc(v.file_name)}</div>
        </div>
        <div class="mgr-actions">
          ${badge}
          <button class="btn secondary btn-sm" data-dl-local="${esc(v.version_id)}">下载到本地</button>
          ${installBtn}
        </div>
      </div>`;
  }).join('');

  const targetText = isModpack
    ? '目标：安装时自动创建新实例；也可以只把整合包文件下载到本地'
    : kind === 'mod' && showTargetSelect
      ? '先在下方选择安装目标：当前实例、某个服务器，或仅下载到本地'
      : inst
        ? `目标实例：<b>${esc(inst.name)}</b>（MC ${esc(inst.mc_version)} · ${esc(inst.loader)}${inst.loader_version ? ' ' + esc(inst.loader_version) : ''}）；也可以只下载到本地`
        : '未选择实例：点“下载到本地”后自己选择保存位置，不会安装到任何实例';
  const serverNote = kind !== 'mod' || isModpack
    ? ''
    : serverTargets.length
      ? '<div class="dim" style="margin-bottom:8px;">安装到服务器时会先核对这个模组版本与服务端的 MC 版本、加载器；不匹配的版本会被禁用，不会装错。装服务器前还会询问是否一并安装必需前置。</div>'
      : '<div class="dim" style="margin-bottom:8px;color:#f0a35e;">还没有 Fabric / Forge / NeoForge / Quilt 服务端。先到「服务器」页创建一个，模组就能直接装到它的 mods 目录。</div>';
  const targetBar = showTargetSelect
    ? `<div class="content-target-bar">
        <div class="field" style="margin:0;min-width:260px;flex:1;">
          <label>安装目标</label>
          <select id="dl-install-target">${targetOptions.join('')}</select>
        </div>
        <div class="dim" id="dl-target-hint" style="flex:1 1 260px;"></div>
      </div>`
    : '';
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(760px,94vw);max-height:86vh;overflow:auto;">
      <div class="modal-title">${isModpack ? '安装' : '下载'} ${esc(entry.title || entry.project_id)}</div>
      <div class="modal-body">
        <div class="dim" style="margin-bottom:8px;">
          ${targetText} · 来源：${source === 'curseforge' ? 'CurseForge' : 'Modrinth'}
        </div>
        ${targetBar}
        ${serverNote}
        ${isModpack
          ? '<div class="dim" style="margin-bottom:8px;">启动器会读取整合包的 MC 版本与加载器，自动下载对应原版、安装加载器、下载全部模组和覆盖配置，完成后直接生成可启动的新实例；也可以只下载整合包文件。</div>'
          : !inst
            ? '<div class="dim" style="margin-bottom:8px;">未选择实例：可把文件直接下载到本地，之后手动放进对应的 mods / shaderpacks / resourcepacks / saves 目录。</div>'
            : (compatible
              ? `<div class="dim" style="margin-bottom:8px;">有 ${compatible} 个版本与当前实例匹配，已排在前面。</div>`
              : '<div class="dim" style="margin-bottom:8px;color:#f0a35e;">没有与当前实例完全匹配的版本；仍可手动选择，但游戏可能无法加载。</div>')}
        ${kind === 'world' ? '<div class="dim" style="margin-bottom:8px;">安装到实例时会解压到 saves；“下载到本地”保留原始压缩包。</div>' : ''}
        ${kind === 'mod' && inst && inst.loader === 'Vanilla' ? '<div class="dim" style="margin-bottom:8px;color:#f0a35e;">当前是 Vanilla 实例，没有安装模组加载器；模组放进 mods 也不会生效。</div>' : ''}
        <div class="dim" style="margin-bottom:8px;">点“下载到本地”后会弹出保存窗口，自己选择保存到哪个文件夹、用什么文件名。</div>
        <div class="mgr-list">${versionRows}</div>
      </div>
      <div class="modal-actions"><button class="btn secondary" id="content-close">关闭</button></div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  mask.querySelector('#content-close').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  // 前置 / 可选依赖可点击，直接查看该依赖自己的版本列表（对齐 HMCL 依赖项的点击交互）。
  // 用事件委托，避免版本行重建后按钮丢失监听。
  mask.addEventListener('click', (e) => {
    const dep = e.target.closest && e.target.closest('[data-dep-project]');
    if (!dep) return;
    e.preventDefault();
    e.stopPropagation();
    const fakeTrigger = document.createElement('button');
    mask.remove();
    openContentVersions({
      project_id: dep.dataset.depProject,
      title: dep.dataset.depName || '前置模组',
      kind: 'mod',
    }, fakeTrigger);
  });

  mask.querySelectorAll('[data-dl-local]').forEach((btn) => {
    btn.onclick = async () => {
      const versionId = btn.dataset.dlLocal;
      const version = versions.find((v) => v.version_id === versionId) || { version_id: versionId, file_name: '' };
      const kindText = contentKindLabel(kind);
      const defaultName = defaultContentFileName(kind, version, entry.title || entry.project_id);
      const savePath = await pickLocalSavePath({
        title: `保存${kindText}到本地`,
        defaultName,
        kind,
      });
      if (!savePath) return;
      const taskId = enqueueTask(
        `下载${kindText}到本地 ${entry.title || entry.project_id}`,
        'content',
        `已选择保存位置：${savePath}`,
        {
          type: 'content_export',
          projectId: entry.project_id,
          versionId,
          kind,
          source,
          savePath,
        },
      );
      close();
      toast(`已加入下载队列：${kindText}，保存到 ${savePath}`, 5000);
      return taskId;
    };
  });

  const targetSel = mask.querySelector('#dl-install-target');
  const targetHint = mask.querySelector('#dl-target-hint');
  const currentTarget = () => (targetSel ? targetSel.value : (inst ? 'instance' : 'local'));
  const targetServer = () => {
    const value = currentTarget();
    if (!value.startsWith('server:')) return null;
    return serverTargets.find((s) => s.id === value.slice('server:'.length)) || null;
  };
  const refreshTargetUi = () => {
    if (isModpack) return;
    const value = currentTarget();
    const server = targetServer();
    let okCount = 0;
    mask.querySelectorAll('[data-content-row]').forEach((row) => {
      const btn = row.querySelector('[data-dl-version]');
      if (!btn) return;
      const version = versions.find((v) => v.version_id === btn.dataset.dlVersion);
      if (!version) return;
      if (value === 'local') {
        btn.style.display = 'none';
        return;
      }
      btn.style.display = '';
      let compat = { ok: true, reason: '' };
      if (server) {
        const c = serverCompat(version, server);
        compat = {
          ok: c.ok,
          reason: c.ok ? '' : `不匹配：该版本需要 ${version.mc_version || '未知版本'} / ${version.loader || '未知加载器'}，服务器是 ${server.mc_version} / ${server.loader}`,
        };
      } else {
        compat = {
          ok: version.compatible !== false,
          reason: version.compatible === false ? '该版本与当前实例的 MC 版本或加载器不匹配' : '',
        };
      }
      if (compat.ok) okCount += 1;
      btn.disabled = !compat.ok;
      btn.classList.toggle('secondary', !compat.ok);
      btn.textContent = server ? '安装到服务器' : '安装到实例';
      btn.title = compat.ok
        ? (server ? `安装到 ${server.name} 的 mods 目录` : '安装到当前实例')
        : compat.reason;
    });
    if (targetHint) {
      if (server) {
        const color = okCount ? '' : 'color:#f0a35e;';
        targetHint.innerHTML = `<span style="${color}">${esc(server.name)}：MC ${esc(server.mc_version)} · ${esc(server.loader)}；当前列表有 ${okCount} 个版本匹配。不匹配的版本不能安装。</span>`;
      } else if (value === 'local') {
        targetHint.textContent = '只把文件下载到本地，不安装到任何实例或服务器。';
      } else if (inst) {
        targetHint.textContent = `当前实例：${inst.name}（MC ${inst.mc_version} · ${inst.loader}）`;
      }
    }
  };
  if (targetSel) {
    targetSel.value = defaultTarget;
    targetSel.onchange = refreshTargetUi;
    refreshTargetUi();
  }

  mask.querySelectorAll('[data-dl-version]').forEach((btn) => {
    btn.onclick = async () => {
      const versionId = btn.dataset.dlVersion;
      const version = versions.find((v) => v.version_id === versionId) || { version_id: versionId };
      btn.disabled = true;
      if (isModpack) {
        btn.textContent = '已加入队列';
        enqueueTask(
          `安装整合包 ${entry.title || entry.project_id}`,
          'modpack',
          '正在下载并解析整合包…',
          {
            type: 'modpack_install',
            projectId: entry.project_id,
            versionId,
            source,
          },
        );
        close();
        toast('已加入下载队列，可在右下角任务栏查看', 3500);
        return;
      }

      const server = targetServer();
      const target = currentTarget();
      if (target === 'local') return;
      if (server) {
        const compat = serverCompat(version, server);
        if (!compat.ok) {
          toast(`这个版本不能装到 ${server.name}：需要 ${version.mc_version || '未知版本'} / ${version.loader || '未知加载器'}，服务器是 ${server.mc_version} / ${server.loader}`, 9000);
          btn.disabled = false;
          return;
        }
      }
      if (!server && !inst) return;
      btn.textContent = '解析前置…';
      const kindText = contentKindLabel(kind);
      close();
      try {
        await openContentInstallPlan(entry, version, kind, source, server ? null : inst, ({ dependencies }) => {
          if (server) {
            enqueueTask(
              `安装${kindText}到服务器 ${entry.title || entry.project_id}`,
              'content',
              `正在下载到 ${server.name}/mods…`,
              {
                type: 'content_install_server',
                projectId: entry.project_id,
                versionId,
                kind,
                source,
                serverId: server.id,
                dependencies,
              },
            );
          } else {
            enqueueTask(
              `下载${kindText} ${entry.title || entry.project_id}`,
              'content',
              `正在解析 ${kindText} 文件…`,
              {
                type: 'content_install',
                projectId: entry.project_id,
                versionId,
                kind,
                source,
                instanceId: inst.id,
                dependencies,
              },
            );
          }
        }, server);
      } catch (err) {
        const msg = typeof err === 'string' ? err : (err && err.message) || '解析安装计划失败';
        toast(msg, 9000);
      }
    };
  });

}

async function openContentInstallPlan(entry, version, kind, source, inst, onConfirm, server = null) {
  const sourceLabel = source === 'curseforge' ? 'CurseForge' : 'Modrinth';
  // 勾选状态按 projectId 保存，重新计算计划后仍然保留。
  const selected = new Set();
  const picked = new Map();
  const known = new Set();
  const expanded = new Set();
  const versionCache = new Map();
  const loadingVersion = new Set();
  let plan = null;
  let busy = false;

  const requestPlan = () => {
    const depOverrides = [...picked.entries()].map(([projectId, versionId]) => ({ projectId, versionId }));
    const base = {
      projectId: entry.project_id,
      versionId: version.version_id,
      kind,
      source,
      depOverrides,
    };
    return server
      ? call('plan_content_install_server', { ...base, serverId: server.id })
      : call('plan_content_install', { ...base, instanceId: inst.id });
  };

  const targetHtml = server
    ? `目标服务器：<b>${esc(server.name)}</b>（MC ${esc(server.mc_version)} · ${esc(server.loader)}${server.loader_version ? ' ' + esc(server.loader_version) : ''}）`
    : `目标实例：<b>${esc(inst.name)}</b>`;
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(760px,95vw);max-height:88vh;overflow:auto;">
      <div class="modal-title">确认安装 · ${esc(entry.title || entry.project_id)}</div>
      <div class="modal-body">
        <div class="dim" style="margin-bottom:6px;">${targetHtml} · 来源：${sourceLabel}</div>
        <div class="dim" style="margin-bottom:8px;">安装目录：<span class="path-line" id="plan-dir">—</span></div>
        <div id="plan-alerts"></div>
        <div id="plan-main-slot"></div>
        <div id="plan-deps-slot"></div>
        <div class="dim" id="plan-summary" style="margin-top:10px;"></div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="plan-cancel">取消</button>
        <button class="btn" id="plan-confirm" disabled>确认安装</button>
      </div>
    </div>`;
  document.body.appendChild(mask);

  // 先给出可见反馈：解析前置在依赖多时要跑很多次平台请求。
  const showLoading = () => {
    mask.querySelector('#plan-alerts').innerHTML = '';
    mask.querySelector('#plan-main-slot').innerHTML = '';
    mask.querySelector('#plan-deps-slot').innerHTML = '<div class="dim" style="margin-top:10px;">正在解析前置模组，请稍候…</div>';
    mask.querySelector('#plan-summary').textContent = '';
    const btn = mask.querySelector('#plan-confirm');
    btn.disabled = true;
    btn.textContent = '解析中…';
  };

  const loadVersions = async (pid) => {
    if (versionCache.has(pid) || loadingVersion.has(pid)) return;
    loadingVersion.add(pid);
    try {
      const list = await call('content_versions', {
        projectId: pid,
        source,
        kind,
        mcVersion: plan.mcVersion || '',
        loader: plan.loader || 'vanilla',
      });
      versionCache.set(pid, Array.isArray(list) ? list : []);
    } catch (err) {
      versionCache.set(pid, []);
      toast(typeof err === 'string' ? err : (err && err.message) || '读取前置版本失败', 7000);
    } finally {
      loadingVersion.delete(pid);
      if (expanded.has(pid)) render();
    }
  };

  const render = () => {
    mask.querySelector('#plan-dir').textContent = plan.targetDir || '—';
    const conflictHtml = (plan.conflicts || []).map((c) => `<div class="dim" style="color:#ff8d8d;">冲突：${esc(c)}</div>`).join('');
    const warningHtml = (plan.warnings || []).map((w) => `<div class="dim" style="color:#f0a35e;">前置提示：${esc(w)}</div>`).join('');
    mask.querySelector('#plan-alerts').innerHTML = conflictHtml + warningHtml;

    const main = plan.main || {};
    mask.querySelector('#plan-main-slot').innerHTML = `
      <div class="plan-main">
        <div class="plan-main-name">${esc(main.name || entry.title || entry.project_id)}<span class="plan-tag req">主文件</span></div>
        <div class="plan-dep-sub">${esc(main.versionName || main.fileName || '')} · ${main.size ? formatBytes(main.size) : '大小未知'}${main.installed ? ' · <span class="plan-ok">已安装，无需下载</span>' : ''}</div>
      </div>`;

    const deps = plan.dependencies || [];
    deps.forEach((d) => {
      if (!known.has(d.projectId)) {
        known.add(d.projectId);
        // 必需前置默认勾选；可选前置交给用户自己决定；已装的默认跳过。
        if (d.role === 'required' && !d.installed) selected.add(d.projectId);
      }
    });
    const chosenCount = deps.filter((d) => selected.has(d.projectId)).length;
    const headHtml = deps.length
      ? `<div class="plan-deps-head">
          <b>前置模组</b>
          <span class="dim">共 ${deps.length} 个 · 已选 ${chosenCount} 个</span>
          <span style="flex:1;"></span>
          <button class="btn secondary btn-sm" data-plan-all="1">全选</button>
          <button class="btn secondary btn-sm" data-plan-none="1">全不选</button>
        </div>`
      : `<div class="dim" style="margin-top:10px;">这个版本没有声明前置模组。</div>`;

    const rows = deps.map((d) => {
      const pid = d.projectId;
      const checked = selected.has(pid);
      const tags = [];
      if (d.role === 'optional') tags.push('<span class="plan-tag">可选</span>');
      else tags.push('<span class="plan-tag req">必需</span>');
      if (d.depth > 1) tags.push(`<span class="plan-tag dim">${d.depth} 层</span>`);
      if (d.installed) tags.push('<span class="plan-tag ok">已安装</span>');
      const installedLabel = d.installedFile ? shortFileName(d.installedFile) : (d.installedVersionId ? '其他版本' : '');
      const replaceHint = d.installedVersionId && d.installedVersionId !== d.version_id
        ? `<div class="plan-dep-warn">已装 ${esc(installedLabel)}，这里选的是 ${esc(d.versionName || d.fileName || d.version_id)}，勾选后会替换旧文件</div>`
        : '';
      let pickHtml = '';
      if (expanded.has(pid)) {
        const list = versionCache.get(pid);
        let options;
        if (!list) {
          options = '<option value="">正在读取版本…</option>';
          loadVersions(pid);
        } else if (!list.length) {
          options = '<option value="">没有可用版本</option>';
        } else {
          const current = picked.get(pid) || d.version_id;
          options = list.map((v) => {
            const label = `${v.name || v.file_name || v.version_id}${v.release_type && v.release_type !== 'release' ? ` · ${v.release_type}` : ''}${v.date ? ` · ${String(v.date).slice(0, 10)}` : ''}`;
            return `<option value="${esc(v.version_id)}" ${v.version_id === current ? 'selected' : ''}>${esc(label)}</option>`;
          }).join('');
        }
        pickHtml = `<div class="plan-dep-vers">
            <select data-dep-select="${esc(pid)}">${options}</select>
            <button class="btn secondary btn-sm" data-dep-reset="${esc(pid)}" title="按平台推荐版本重新解析">恢复推荐</button>
          </div>`;
      }
      return `
        <div class="plan-dep">
          <label class="plan-dep-check">
            <input type="checkbox" data-dep-check="${esc(pid)}" ${checked ? 'checked' : ''} />
          </label>
          <div class="plan-dep-main">
            <div class="plan-dep-title">${esc(d.name || pid)} ${tags.join('')}</div>
            <div class="plan-dep-sub">${esc(d.versionName || d.fileName || '')}${d.installedVersionId ? ` · 已装 ${esc(installedLabel)}` : ''} · ${d.size ? formatBytes(d.size) : '大小未知'}</div>
            ${replaceHint}
          </div>
          <div class="plan-dep-actions">
            <button class="btn secondary btn-sm" data-dep-ver="${esc(pid)}">${expanded.has(pid) ? '收起' : '换版本'}</button>
          </div>
        </div>
        ${pickHtml}`;
    }).join('');

    mask.querySelector('#plan-deps-slot').innerHTML = headHtml + `<div class="plan-dep-list">${rows}</div>`;

    const chosen = deps.filter((d) => selected.has(d.projectId));
    const mainFiles = main.installed ? 0 : 1;
    const depFiles = chosen.filter((d) => !d.installed).length;
    const files = mainFiles + depFiles;
    const size = (main.installed ? 0 : (main.size || 0))
      + chosen.reduce((n, d) => n + (d.installed ? 0 : (d.size || 0)), 0);
    mask.querySelector('#plan-summary').innerHTML = `将下载 <b>${files}</b> 个文件，合计约 <b>${formatBytes(size)}</b>；已安装的文件会跳过。`;

    const btn = mask.querySelector('#plan-confirm');
    btn.disabled = !!plan.blocked || busy || files === 0;
    btn.textContent = plan.blocked
      ? '存在冲突，无法安装'
      : (files === 0 ? '已全部安装' : `确认安装（${files} 个文件）`);
  };

  const refreshPlan = async () => {
    busy = true;
    const btn = mask.querySelector('#plan-confirm');
    btn.disabled = true;
    btn.textContent = '重新计算…';
    try {
      plan = await fetchPlan();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '重新计算安装计划失败', 8000);
    }
    busy = false;
    render();
  };

  mask.addEventListener('click', (e) => {
    if (e.target === mask) { closeModal(); return; }
    if (e.target.closest('[data-plan-all]')) {
      (plan.dependencies || []).forEach((d) => selected.add(d.projectId));
      render();
      return;
    }
    if (e.target.closest('[data-plan-none]')) {
      selected.clear();
      render();
      return;
    }
    const verBtn = e.target.closest('[data-dep-ver]');
    if (verBtn) {
      const pid = verBtn.dataset.depVer;
      if (expanded.has(pid)) expanded.delete(pid); else expanded.add(pid);
      render();
      return;
    }
    const resetBtn = e.target.closest('[data-dep-reset]');
    if (resetBtn) {
      picked.delete(resetBtn.dataset.depReset);
      expanded.delete(resetBtn.dataset.depReset);
      refreshPlan();
    }
  });

  mask.addEventListener('change', (e) => {
    const box = e.target.closest('[data-dep-check]');
    if (box) {
      const pid = box.dataset.depCheck;
      if (box.checked) selected.add(pid); else selected.delete(pid);
      render();
      return;
    }
    const sel = e.target.closest('[data-dep-select]');
    if (sel && sel.value) {
      picked.set(sel.dataset.depSelect, sel.value);
      refreshPlan();
    }
  });

  mask.querySelector('#plan-cancel').onclick = closeModal;
  mask.querySelector('#plan-confirm').onclick = () => {
    if (!plan || plan.blocked || busy) return;
    const dependencies = (plan.dependencies || [])
      .filter((d) => selected.has(d.projectId))
      .map((d) => ({ projectId: d.projectId, versionId: d.version_id }));
    closeModal();
    onConfirm({ dependencies });
  };

  // 平台接口偶尔瞬断（connection reset 之类），自动再试一次，仍失败才显示错误界面。
  const fetchPlan = async () => {
    try {
      return await requestPlan();
    } catch (first) {
      await new Promise((r) => setTimeout(r, 700));
      return requestPlan();
    }
  };

  showLoading();
  try {
    plan = await fetchPlan();
    render();
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '解析安装计划失败';
    mask.querySelector('#plan-deps-slot').innerHTML = `<div class="dim" style="color:#ff8d8d;margin:10px 0;">${esc(msg)}</div>
      <div class="dim">可以点下面的“重试”再解析一次，或关掉弹窗只下载主文件（到下载页的“下载到本地”）。</div>`;
    const btn = mask.querySelector('#plan-confirm');
    btn.disabled = false;
    btn.textContent = '重试';
    btn.onclick = async () => {
      showLoading();
      try {
        plan = await fetchPlan();
        render();
      } catch (e2) {
        const m2 = typeof e2 === 'string' ? e2 : (e2 && e2.message) || '解析安装计划失败';
        toast(m2, 8000);
        btn.disabled = false;
        btn.textContent = '重试';
      }
    };
  }
}

async function downloadVersion(versionId, trigger = null, instanceName = null) {
  if (state.taskChannels.game) {
    toast('已有游戏版本正在下载，请等它完成');
    return;
  }
  if (trigger) { trigger.disabled = true; trigger.textContent = '下载中…'; }
  const taskId = startTask(`下载游戏 ${versionId}`, 'game', '正在拉取版本清单…');
  state.provisionChannel = 'game';
  try {
    const local = await call('download_version', { versionId, instanceName });
    state.localVersions = await call('list_local_versions');
    state.selectedInstance = local.id;
    updateTask(taskId, 100, '游戏及依赖下载完成，可直接启动', 'done');
    delete state.taskChannels.game;
    state.provisionChannel = '';
    if (state.activeTask === taskId) state.activeTask = null;
    // 留在下载页，只刷新条目按钮；已安装仍可点“新建安装”装另一个加载器。
    const list = $('#dl-list');
    if (list) renderEntryList(list);
    else if (trigger) { trigger.textContent = '新建安装'; trigger.disabled = false; }
    toast(`版本 ${versionId} 下载完成，可到启动页选择`);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
    updateTask(taskId, 0, msg, 'failed');
    delete state.taskChannels.game;
    state.provisionChannel = '';
    if (state.activeTask === taskId) state.activeTask = null;
    if (trigger) { trigger.disabled = false; trigger.textContent = '下载'; }
    toast(msg, 8000);
  }
}

/* ---------------- 整合包导出 ---------------- */
function safeExportName(raw) {
  return String(raw || '整合包')
    .replace(/[\\/:*?"<>|]/g, '_')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 100) || '整合包';
}

async function pickModpackSavePath(defaultName, format = 'mrpack') {
  const isCf = format === 'curseforge';
  try {
    const selected = await invoke('plugin:dialog|save', {
      options: {
        title: '导出整合包',
        defaultPath: defaultName,
        filters: [{
          name: isCf ? 'CurseForge 整合包' : 'Modrinth 整合包',
          extensions: [isCf ? 'zip' : 'mrpack'],
        }],
      },
    });
    if (typeof selected === 'string') return selected;
    if (selected && typeof selected === 'object') return selected.path || selected.filePath || '';
    return '';
  } catch (err) {
    const manual = window.prompt('无法打开保存对话框，请填写导出文件的完整路径：', defaultName);
    return manual ? manual.trim() : '';
  }
}

function openExportModpackDialog(instanceId) {
  const v = state.localVersions.find((x) => x.id === instanceId);
  if (!v) { toast('实例不存在'); return; }
  if (document.getElementById('modal-mask')) closeModal();
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(560px,92vw);">
      <div class="modal-title">导出整合包 · ${esc(v.name)}</div>
      <div class="modal-body">
        <div class="field">
          <label>导出格式</label>
          <select id="export-format">
            <option value="mrpack">Modrinth .mrpack（推荐）</option>
            <option value="curseforge">CurseForge .zip</option>
          </select>
          <div class="dim" id="export-format-tip">会被 HMCL、Prism、Modrinth App 等支持 .mrpack 的启动器识别。加载器版本会写进清单，导入时自动安装对应的 Minecraft、${esc(v.loader)}。</div>
        </div>
        <div class="field">
          <label>包含内容</label>
          <div class="export-cats">
            <label class="check-row"><input type="checkbox" data-export-cat="mods" checked /><span>模组 mods</span></label>
            <label class="check-row"><input type="checkbox" data-export-cat="config" checked /><span>配置 config / 脚本</span></label>
            <label class="check-row"><input type="checkbox" data-export-cat="resourcepacks" checked /><span>资源包</span></label>
            <label class="check-row"><input type="checkbox" data-export-cat="shaderpacks" checked /><span>光影</span></label>
            <label class="check-row"><input type="checkbox" data-export-cat="options" checked /><span>options.txt / servers.dat</span></label>
            <label class="check-row"><input type="checkbox" data-export-cat="saves" /><span>存档 saves（可能很大）</span></label>
          </div>
          <div class="dim">日志、崩溃报告和截图不会被导出。</div>
        </div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="export-cancel">取消</button>
        <button class="btn" id="export-go">选择位置并导出</button>
      </div>
    </div>`;
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  document.body.appendChild(mask);
  document.getElementById('export-cancel').onclick = closeModal;
  const formatSelect = document.getElementById('export-format');
  formatSelect.onchange = () => {
    const cf = formatSelect.value === 'curseforge';
    document.getElementById('export-format-tip').textContent = cf
      ? '标准 CurseForge 整合包：manifest.json + overrides/，可被 CurseForge App、Prism、HMCL 等识别。'
      : `会被 HMCL、Prism、Modrinth App 等支持 .mrpack 的启动器识别。加载器版本会写进清单，导入时自动安装对应的 Minecraft、${v.loader}。`;
  };
  document.getElementById('export-go').onclick = async () => {
    const format = formatSelect.value;
    const categories = [...document.querySelectorAll('[data-export-cat]:checked')]
      .map((el) => el.dataset.exportCat);
    if (!categories.length) { toast('至少选择一类要导出的内容'); return; }
    const includeSaves = categories.includes('saves');
    const ext = format === 'curseforge' ? 'zip' : 'mrpack';
    const suffix = `${v.mc_version || 'mc'}-${v.loader || 'vanilla'}${v.loader_version ? '-' + v.loader_version : ''}`;
    const defaultName = `${safeExportName(v.name)}-${suffix}.${ext}`;
    const dest = await pickModpackSavePath(defaultName, format);
    if (!dest) return;
    closeModal();
    if (state.taskChannels['modpack-export']) {
      toast('已有整合包正在导出，请等它完成');
      return;
    }
    const taskId = startTask(`导出整合包 ${v.name}`, 'modpack-export', '正在打包实例文件…');
    try {
      const result = await call('export_modpack', {
        versionId: instanceId, dest, includeSaves, format, categories,
      });
      const size = result.bytes >= 1024 * 1024
        ? `${(result.bytes / 1024 / 1024).toFixed(1)} MB`
        : `${Math.max(1, Math.round((result.bytes || 0) / 1024))} KB`;
      updateTask(taskId, 100, `已打包 ${result.fileCount} 个文件，共 ${size}`, 'done');
      delete state.taskChannels['modpack-export'];
      if (state.activeTask === taskId) state.activeTask = null;
      toast(`整合包已导出：${result.path}`, 9000);
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '导出失败';
      updateTask(taskId, 0, msg, 'failed');
      delete state.taskChannels['modpack-export'];
      if (state.activeTask === taskId) state.activeTask = null;
      toast(msg, 9000);
    }
  };
}

/* ---------------- 本地整合包安装 ---------------- */
// 把 Tauri 文件选择器返回的 string / string[] / {path}[] 统一成绝对路径数组。
function normalizeDialogPaths(selected) {
  if (typeof selected === 'string') return [selected];
  if (Array.isArray(selected)) {
    return selected.map((item) => {
      if (typeof item === 'string') return item;
      if (item && typeof item === 'object') return item.path || item.filePath || '';
      return '';
    }).filter(Boolean);
  }
  if (selected && typeof selected === 'object') {
    return [selected.path || selected.filePath || ''].filter(Boolean);
  }
  return [];
}

// 通过 Tauri 原生文件选择器拿绝对路径；dialog 插件失败时退回手填路径。
async function pickLocalModpackFile() {
  try {
    const selected = await invoke('plugin:dialog|open', {
      options: {
        multiple: false,
        directory: false,
        title: '选择本地整合包',
        filters: [{ name: 'Minecraft 整合包', extensions: ['mrpack', 'zip'] }],
      },
    });
    return normalizeDialogPaths(selected)[0] || '';
  } catch (err) {
    const manual = window.prompt('无法打开文件选择器，请填写整合包绝对路径（.mrpack / .zip）：');
    return manual ? manual.trim() : '';
  }
}

async function previewLocalModpack(path) {
  if (!path) return;
  let info;
  try {
    info = await call('inspect_local_modpack', { path });
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '读取整合包失败';
    toast(msg, 9000);
    return;
  }
  showModpackPreview(info, path);
}

/** 整合包安装前确认窗口：本地文件和网址下载共用同一套预览。 */
function showModpackPreview(info, installPath) {
  const warnings = (info.warnings || []).map((w) => `<div class="dim" style="color:#f0a35e;">${esc(w)}</div>`).join('');
  const sourceRow = info.sourceUrl
    ? `<div class="mgr-row"><div class="mgr-info"><div class="instance-name">来源网址</div><div class="muted path-line" title="${esc(info.sourceUrl)}">${esc(info.sourceUrl)}</div></div></div>`
    : '';
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(680px,94vw);max-height:86vh;overflow:auto;">
      <div class="modal-title">确认安装整合包 · ${esc(info.name)}</div>
      <div class="modal-body">
        <div class="mgr-list">
          <div class="mgr-row"><div class="mgr-info"><div class="instance-name">${esc(info.name)} ${esc(info.version || '')}</div><div class="muted">MC ${esc(info.mcVersion || '未声明')} · ${esc(info.loader || 'Vanilla')}${info.loaderVersion ? ' ' + esc(info.loaderVersion) : ''}</div></div></div>
          <div class="mgr-row"><div class="mgr-info"><div class="instance-name">文件清单</div><div class="muted">${info.fileCount} 个下载文件 · 约 ${formatBytes((info.totalSize || 0) + (info.archiveSize || 0))}（含整合包本体）</div></div></div>
          <div class="mgr-row"><div class="mgr-info"><div class="instance-name">覆盖目录</div><div class="muted">${esc(info.contentDirs || '无覆盖文件')}</div></div></div>
          ${sourceRow}
        </div>
        ${warnings}
        <div class="dim" style="margin-top:8px;">安装会新建一个实例，并自动下载对应 Minecraft、加载器和清单内文件。</div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="pack-preview-cancel">取消</button>
        <button class="btn" id="pack-preview-install">确认安装</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  mask.querySelector('#pack-preview-cancel').onclick = closeModal;
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  mask.querySelector('#pack-preview-install').onclick = () => {
    closeModal();
    installLocalModpackPath(installPath || info.path, info.name);
  };
}

async function installLocalModpackPath(path, displayName = '') {
  if (!path) return;
  const name = displayName || String(path).split(/[\\/]/).pop() || '本地整合包';
  enqueueTask(`安装本地整合包 ${name}`, 'modpack', '正在读取整合包…', {
    type: 'local_modpack_install',
    path,
  });
}

async function installLocalModpackDialog() {
  const path = await pickLocalModpackFile();
  if (!path) return;
  await previewLocalModpack(path);
}

/* ---------------- 从自定义网址安装整合包 ---------------- */
/** 校验用户填的网址：只接受 http/https，没写协议时自动补 https；返回 { url } 或 { error }。 */
function parseUrlPackInput(raw) {
  const trimmed = String(raw || '').trim();
  if (!trimmed) return { error: '请输入整合包下载网址' };
  if (trimmed.length > 4096) return { error: '网址过长，请检查后重试' };
  const withScheme = trimmed.includes('://') ? trimmed : `https://${trimmed}`;
  let parsed;
  try {
    parsed = new URL(withScheme);
  } catch (_) {
    return { error: '网址格式无效，请检查后重试' };
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return { error: '只支持 http:// 或 https:// 开头的下载网址' };
  }
  if (!parsed.hostname) return { error: '网址缺少域名' };
  return { url: parsed.href };
}

/** 把网址加入后台任务：先下载到缓存并解析清单，完成后弹出确认安装窗口。 */
function startUrlModpackFetch(raw, errEl) {
  const check = parseUrlPackInput(raw);
  if (check.error) {
    if (errEl) errEl.textContent = check.error;
    return false;
  }
  if (errEl) errEl.textContent = '';
  let host = '';
  try { host = new URL(check.url).hostname; } catch (_) { /* 已校验过，忽略 */ }
  if (document.getElementById('modal-mask')) closeModal();
  enqueueTask(`从网址下载整合包${host ? ' · ' + host : ''}`, 'modpack', '下载整合包', {
    type: 'url_modpack_fetch',
    url: check.url,
  });
  return true;
}

function openUrlModpackDialog() {
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(620px,94vw);">
      <div class="modal-title">从网址安装整合包</div>
      <div class="modal-body">
        <div class="field">
          <label>整合包下载直链（http / https）</label>
          <input type="text" id="url-pack-input" placeholder="https://example.com/pack.mrpack" autocomplete="off" spellcheck="false" />
        </div>
        <div class="dim" style="margin-top:8px;">支持 Modrinth <code>.mrpack</code>、CurseForge <code>.zip</code>、MultiMC / Prism / HMCL 导出的 <code>.zip</code> 整合包直链。</div>
        <div class="dim" style="margin-top:4px;">需要是文件的下载直链（论坛帖子、网盘分享页等网页地址无法直接下载，也不支持需要登录才能下载的链接）。启动器会先下载到本地并解析清单，确认版本和加载器后再创建实例。</div>
        <div class="dim" id="url-pack-error" style="color:#ff8d8d;min-height:18px;margin-top:8px;"></div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="url-pack-cancel">取消</button>
        <button class="btn" id="url-pack-go">下载并检查</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const input = mask.querySelector('#url-pack-input');
  const err = mask.querySelector('#url-pack-error');
  const submit = () => startUrlModpackFetch(input.value, err);
  mask.querySelector('#url-pack-cancel').onclick = closeModal;
  mask.addEventListener('click', (e) => { if (e.target === mask) closeModal(); });
  mask.querySelector('#url-pack-go').onclick = submit;
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
  input.addEventListener('input', () => { err.textContent = ''; });
  setTimeout(() => input.focus(), 30);
}

/* HMCL 式游戏安装向导：原版 / 加载器在同一个弹窗里选，安装一次完成。 */
const GAME_LOADER_OPTIONS = [
  { value: 'vanilla', label: '原版（不安装加载器）' },
  { value: 'fabric', label: 'Fabric' },
  { value: 'quilt', label: 'Quilt' },
  { value: 'forge', label: 'Forge' },
  { value: 'neoforge', label: 'NeoForge' },
  { value: 'liteloader', label: 'LiteLoader（仅旧版本）' },
  { value: 'optifine', label: 'OptiFine' },
];

/** Windows 下不能用作文件夹名的保留设备名。 */
const WINDOWS_RESERVED_NAMES = new Set([
  'CON', 'PRN', 'AUX', 'NUL',
  ...Array.from({ length: 9 }, (_, i) => `COM${i + 1}`),
  ...Array.from({ length: 9 }, (_, i) => `LPT${i + 1}`),
]);

/** 实例名规则，与后端 validate_instance_name 保持一致：中间允许特殊符号，只有开头和结尾必须是英文字母或数字。 */
function instanceNameError(raw) {
  const v = String(raw || '').trim();
  if (!v) return '实例名不能为空';
  if (v.length > 64) return '实例名最多 64 个字符';
  if (/[^\x20-\x7e]/.test(v)) return '实例名必须是英文，不能用中文或其他语言';
  const bad = v.match(/[\\/:*?"<>|]/);
  if (bad) return `实例名不能包含「${bad[0]}」，这些字符不能用在文件夹名里`;
  if (!/^[A-Za-z0-9]/.test(v)) return '开头必须是英文字母或数字，不能是空格或特殊符号';
  if (!/[A-Za-z0-9]$/.test(v)) return '结尾必须是英文字母或数字，不能是空格或特殊符号';
  if (WINDOWS_RESERVED_NAMES.has(v.split('.')[0].trim().toUpperCase())) {
    return `「${v}」是 Windows 保留名称，不能用作实例名`;
  }
  return '';
}

async function openGameInstallDialog(versionId, trigger) {
  const loaderOptions = GAME_LOADER_OPTIONS.map((o) =>
    `<option value="${esc(o.value)}">${esc(o.label)}</option>`
  ).join('');
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card" style="width:min(560px,94vw);">
      <div class="modal-title">安装 Minecraft ${esc(versionId)}</div>
      <div class="modal-body">
        <div class="form-grid">
          <div class="field">
            <label>加载器</label>
            <select id="game-install-loader">${loaderOptions}</select>
          </div>
          <div class="field" id="game-install-version-field" style="display:none;">
            <label>加载器版本</label>
            <select id="game-install-version"></select>
          </div>
          <div class="field">
            <label>实例名称</label>
            <div class="row" style="align-items:center;width:100%;">
              <input type="text" id="game-install-name" maxlength="64" autocomplete="off" spellcheck="false" style="flex:1;min-width:0;" />
              <button class="btn secondary" id="game-install-name-reset" style="width:auto;flex-shrink:0;" title="恢复默认名称">默认</button>
            </div>
            <div class="dim" id="game-install-name-hint">可包含英文、数字和常见特殊符号，开头和结尾必须是英文字母或数字。</div>
          </div>
        </div>
        <div class="dim" id="game-install-status" style="min-height:20px;"></div>
        <div class="dim" style="margin-top:6px;">会一次性下载原版客户端、加载器和全部依赖库/资源，完成后可直接启动；这也是 HMCL 安装向导的做法。</div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="game-install-cancel">取消</button>
        <button class="btn" id="game-install-start">下载并安装</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  const loaderSel = mask.querySelector('#game-install-loader');
  const versionField = mask.querySelector('#game-install-version-field');
  const versionSel = mask.querySelector('#game-install-version');
  const status = mask.querySelector('#game-install-status');
  const startBtn = mask.querySelector('#game-install-start');
  const nameInput = mask.querySelector('#game-install-name');
  const nameHint = mask.querySelector('#game-install-name-hint');
  const nameReset = mask.querySelector('#game-install-name-reset');
  const cache = {};
  let installing = false;
  let nameTouched = false;

  const defaultName = () => {
    const loader = loaderSel.value;
    if (loader === 'vanilla') return versionId;
    const ver = versionSel.value || '';
    return ver ? `${versionId}-${loader}-${ver}` : `${versionId}-${loader}`;
  };

  // 校验名称并同步按钮 / 提示；返回错误文案（空串表示通过）。
  const refreshName = () => {
    const err = instanceNameError(nameInput.value);
    nameHint.textContent = err || '可包含英文、数字和常见特殊符号，开头和结尾必须是英文字母或数字。';
    nameHint.style.color = err ? '#ff8d8d' : '';
    const noLoaderVer = loaderSel.value !== 'vanilla' && !versionSel.value;
    startBtn.disabled = !!err || noLoaderVer || !!status.dataset.blocked;
    return err;
  };

  const fillDefaultName = () => {
    nameInput.value = defaultName();
    nameTouched = false;
    refreshName();
  };

  nameInput.oninput = () => {
    nameTouched = true;
    refreshName();
  };
  nameReset.onclick = () => fillDefaultName();

  const refresh = async () => {
    const loader = loaderSel.value;
    versionField.style.display = loader === 'vanilla' ? 'none' : '';
    versionSel.innerHTML = '';
    delete status.dataset.blocked;
    startBtn.disabled = false;
    if (loader === 'vanilla') {
      status.textContent = '将安装 Mojang 原版，并补齐依赖库与资源文件。';
      if (!nameTouched) fillDefaultName(); else refreshName();
      return;
    }
    startBtn.disabled = true;
    status.textContent = `正在读取 ${loaderLabel(loader)} 版本…`;
    try {
      if (!cache[loader]) {
        cache[loader] = await call('list_loader', { loader, mcVersion: versionId });
      }
      const versions = (cache[loader] || []).slice().sort((a, b) =>
        String(b.version).localeCompare(String(a.version), 'en', { numeric: true, sensitivity: 'base' })
      );
      if (!versions.length) {
        status.textContent = `Minecraft ${versionId} 没有可用的 ${loaderLabel(loader)} 版本。`;
        return;
      }
      const preferred = versions.find((v) => v.stable) || versions[0];
      versionSel.innerHTML = versions.map((v) =>
        `<option value="${esc(v.version)}" ${v.version === preferred.version ? 'selected' : ''}>${esc(loaderVersionText(loader, v.version))}${v.stable ? '（稳定）' : '（测试）'}</option>`
      ).join('');
      status.textContent = `共 ${versions.length} 个版本；默认选最新稳定版，安装时会一并补齐依赖库与资源。`;
      if (!nameTouched) fillDefaultName(); else refreshName();
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '加载器版本读取失败';
      status.textContent = msg;
      status.dataset.blocked = '1';
      startBtn.disabled = true;
    }
  };
  loaderSel.onchange = refresh;
  versionSel.onchange = () => {
    if (!nameTouched) fillDefaultName(); else refreshName();
  };
  mask.querySelector('#game-install-cancel').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  startBtn.onclick = async () => {
    if (installing) return;
    const loader = loaderSel.value;
    const loaderVersion = loader === 'vanilla' ? '' : versionSel.value;
    if (loader !== 'vanilla' && !loaderVersion) {
      toast('请选择加载器版本');
      return;
    }
    const nameErr = instanceNameError(nameInput.value);
    if (nameErr) {
      toast(nameErr, 6000);
      refreshName();
      return;
    }
    const customName = nameInput.value.trim() === defaultName() ? null : nameInput.value.trim();
    if (loader === 'vanilla' && state.taskChannels.game) {
      toast('已有游戏版本正在下载，请等它完成');
      return;
    }
    if (loader !== 'vanilla' && state.taskChannels.loader) {
      toast('已有加载器正在安装，请等它完成');
      return;
    }
    installing = true;
    startBtn.disabled = true;
    close();
    if (loader === 'vanilla') {
      await downloadVersion(versionId, trigger, customName);
    } else {
      await installLoader(loader, versionId, loaderVersion, trigger, customName);
    }
  };
  refresh();
}

function loaderLabel(value) {
  const found = GAME_LOADER_OPTIONS.find((o) => o.value === value);
  return found ? found.label.replace('（仅旧版本）', '') : value;
}

function loaderVersionText(loader, version) {
  const raw = String(version || '');
  if (String(loader || '').toLowerCase() !== 'optifine') return raw;
  return raw.replace(/^HD_U_?/, 'HD U ').replace(/_/g, ' ');
}

/* 加载器面板：MC 版本从清单下拉选择，不再手填；选好后自动列出该版本可用的加载器。 */
async function renderLoaderPanel(list) {
  let manifest = [];
  try {
    manifest = await call('get_manifest');
  } catch (_) { /* 离线时仍可用当前实例的 MC 版本 */ }
  const releaseVersions = manifest.filter((v) => v.version_type === 'release').map((v) => v.id);
  const allVersions = manifest.map((v) => v.id);
  const current = state.localVersions.find((v) => v.id === state.selectedInstance);
  const preferred = state.loader.mcVersion || (current && current.mc_version) || releaseVersions[0] || allVersions[0] || '';
  const options = (allVersions.length ? allVersions : [preferred]).filter(Boolean).map((id) =>
    `<option value="${esc(id)}" ${id === preferred ? 'selected' : ''}>${esc(id)}${releaseVersions.includes(id) ? '' : '（快照）'}</option>`
  ).join('');

  list.innerHTML = `
    <div class="form-grid">
      <div class="field">
        <label>游戏版本（加载器会安装到这个版本，不会重复下载完整原版）</label>
        <select id="loader-mc">${options || '<option value="">暂无可用版本</option>'}</select>
        <div class="dim">从官方版本清单选择；首次启动时再补齐资源与依赖，安装加载器本身只下载必要文件。</div>
      </div>
      <div class="row">
        <select id="loader-type">
          <option value="fabric">Fabric</option>
          <option value="quilt">Quilt</option>
          <option value="forge">Forge</option>
          <option value="neoforge">NeoForge</option>
          <option value="liteloader">LiteLoader</option>
          <option value="optifine">OptiFine</option>
        </select>
        <button class="btn secondary" id="loader-list-btn" style="width:auto;">刷新版本</button>
      </div>
      <div class="entry-list" id="loader-versions"></div>
    </div>`;

  const refreshVersions = async () => {
    const mc = $('#loader-mc').value;
    const type = $('#loader-type').value;
    if (!mc) { toast('请选择游戏版本'); return; }
    state.loader.mcVersion = mc;
    const vlist = $('#loader-versions');
    vlist.innerHTML = `<div class="loading-text">正在拉取 ${esc(type)} 版本…</div><div class="loading-bar"></div>`;
    try {
      state.loader.versions = await call('list_loader', { loader: type, mcVersion: mc });
      vlist.innerHTML = state.loader.versions.map((v) => {
        const installed = state.localVersions.some((x) =>
          x.mc_version === mc
          && String(x.loader || '').toLowerCase() === type
          && String(x.loader_version || '') === String(v.version)
        );
        return `
        <div class="entry">
          <div class="entry-main">
            <div class="entry-title">${esc(loaderVersionText(type, v.version))}</div>
            <div class="entry-sub">${esc(v.mc_version)}${v.stable ? ' · 稳定' : ''}</div>
          </div>
          ${installed
            ? '<span class="entry-tag installed">已安装</span>'
            : `<button class="btn secondary" style="width:auto;" data-loader="${esc(v.version)}">安装</button>`}
        </div>`;
      }).join('') || '<div class="muted">该游戏版本没有可用的加载器版本。</div>';
      vlist.querySelectorAll('[data-loader]').forEach((b) => {
        b.onclick = () => installLoader(type, mc, b.dataset.loader, b);
      });
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '拉取失败';
      vlist.innerHTML = `<div class="muted">${esc(msg)}</div>`;
    }
  };
  $('#loader-list-btn').onclick = refreshVersions;
  $('#loader-type').onchange = refreshVersions;
  $('#loader-mc').onchange = refreshVersions;
  refreshVersions();
}

async function installLoader(type, mc, loaderVersion, trigger, instanceName = null) {
  if (state.taskChannels.loader) {
    toast('已有加载器正在安装，请等它完成');
    return;
  }
  if (trigger) {
    trigger.disabled = true;
    trigger.textContent = '安装中…';
  }
  const taskId = startTask(`安装 ${loaderLabel(type)} ${loaderVersionText(type, loaderVersion)}`, 'loader', '正在准备加载器安装…');
  state.provisionChannel = 'loader';
  try {
    const local = await call('install_loader', { loader: type, mcVersion: mc, loaderVersion, instanceName });
    state.localVersions = await call('list_local_versions');
    state.selectedInstance = local.id;
    updateTask(taskId, 100, '加载器安装完成，已加入启动页实例列表', 'done');
    delete state.taskChannels.loader;
    state.provisionChannel = '';
    if (state.activeTask === taskId) state.activeTask = null;
    const list = $('#dl-list');
    if (list) renderEntryList(list);
    else if (trigger) { trigger.disabled = false; trigger.textContent = '新建安装'; }
    toast(`加载器安装完成：${local.name}（可到启动页选择）`, 5000);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '安装失败';
    updateTask(taskId, 0, msg, 'failed');
    delete state.taskChannels.loader;
    state.provisionChannel = '';
    if (state.activeTask === taskId) state.activeTask = null;
    toast(msg, 8000);
    if (trigger) {
      trigger.disabled = false;
      trigger.textContent = '新建安装';
    }
  }
}

/* ---------------- 设置页 ---------------- */
function languageOptionsHtml() {
  const I = window.LauncherI18n;
  if (!I) return '<option value="system">跟随系统</option>';
  const saved = I.getSetting();
  const effective = I.getEffectiveLabel();
  const opts = [
    `<option value="system" ${saved === 'system' ? 'selected' : ''}>${esc(I.t('跟随系统'))} (${esc(effective)})</option>`,
  ];
  for (const lang of I.LANGUAGES) {
    opts.push(
      `<option value="${esc(lang.code)}" data-i18n-skip ${saved === lang.code ? 'selected' : ''}>${esc(lang.label)}</option>`
    );
  }
  return opts.join('');
}

function renderSettings(view) {
  const c = state.config || {};
  // 旧版只有一个 download_threads；升级时按最多 8 展示，避免 256×256 的连接数。
  const legacyThreads = Math.min(Number(c.download_threads) || 4, 8);
  view.innerHTML = `
    <div class="card form-grid">
      <h3>启动器设置</h3>
      <div class="field">
        <label>界面语言</label>
        <select id="cfg-language">${languageOptionsHtml()}</select>
        <div class="dim">默认跟随电脑系统语言自动切换；也可以在这里手动选择，切换后立即生效并记住选择，不需要再点保存。</div>
      </div>
      <div class="field">
        <label>启动器更新</label>
        <div class="row" style="align-items:center;">
          <div class="dim" style="flex:1;">当前版本 <b style="color:var(--text);">v${esc(state.launcherVersion || '—')}</b>。每次打开启动器会自动检查 GitHub Releases，有新版才提示；也可以在这里手动检查。</div>
          <button class="btn secondary" id="cfg-check-update" style="width:auto;">检查更新</button>
        </div>
      </div>
      <div class="row">
        <div class="field" style="flex:1;">
          <label>初始内存（MB，0 = 按需）</label>
          <input type="number" id="cfg-minmem" value="${c.min_memory_mb ?? 0}" min="0" />
        </div>
        <div class="field" style="flex:1;">
          <label>最大内存（MB）</label>
          <input type="number" id="cfg-maxmem" value="${c.max_memory_mb ?? 2048}" min="1" />
        </div>
      </div>
      <div class="dim" style="margin-top:-6px;">初始内存填 0 时不向 Java 传 <code>-Xms</code>，堆从很小的初始值按需增长，空闲时自动还给系统（HMCL 默认也不传）。最大内存是上限，别超过物理内存的一半。</div>
      <div class="field">
        <label>背景天气（时段按当前时间自动切换）</label>
        <select id="cfg-weather">
          ${WEATHER_OPTIONS.map(([value, label]) =>
            `<option value="${value}" ${(c.weather || 'sunny') === value ? 'selected' : ''}>${label}</option>`
          ).join('')}
          <option value="auto" ${c.weather === 'auto' ? 'selected' : ''}>自动（按现实天气）</option>
        </select>
        <div class="dim">
          自动模式优先使用设备定位，其次使用下面填写的城市，最后才用公网 IP 兜底；每分钟重新检测一次，取不到时保留上一次结果。
        </div>
      </div>
      <div class="field">
        <label>天气定位城市（可选，留空则自动定位）</label>
        <div class="row">
          <input type="text" id="cfg-weather-city" placeholder="例如：永州" value="${esc(c.weather_city || '')}" style="flex:1;" />
          <button class="btn secondary" id="cfg-weather-geo" style="width:auto;">使用当前位置</button>
        </div>
        <div class="dim" id="weather-now">${c.weather === 'auto' && lastAutoWeather.label
          ? `当前：${esc(lastAutoWeather.place ? lastAutoWeather.place + ' · ' : '')}${esc(lastAutoWeather.label)}（${weatherKindLabel(lastAutoWeather.kind)}背景）`
          : '当前天气：自动模式保存后显示'}</div>
      </div>
      <div class="dim">
        每个实例固定使用独立游戏目录（版本隔离）：模组、资源包、光影、存档和配置互不影响；外部实例仍原地读取对方目录。
      </div>
      <details class="settings-advanced">
        <summary>高级设置<span class="dim">下载线程、国内镜像、JVM 参数、其他启动器目录、微软登录</span></summary>
        <div class="settings-advanced-body">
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
          <div class="field">
            <label class="check-row">
              <input type="checkbox" id="cfg-prefer-bmclapi" ${c.prefer_bmclapi !== false ? 'checked' : ''} />
              <span>优先使用 BMCLAPI 国内镜像下载游戏、依赖库与资源，失败自动回退官方源</span>
            </label>
            <div class="dim">默认开启。镜像缺少某个文件或校验不一致时，会自动改用 Mojang 官方地址，不需要手动切源。</div>
          </div>
          <div class="field">
            <label>附加 JVM 参数</label>
            <textarea id="cfg-jvm" placeholder="-XX:+G1GC …">${esc(c.jvm_args || '')}</textarea>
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
            <label>微软登录 Client ID（可选，留空用官方 Minecraft 公共客户端）</label>
            <input type="text" id="cfg-msid" value="${esc(c.microsoft_client_id || '')}" placeholder="留空使用官方 Minecraft 公共客户端" />
            <div class="dim">
              留空时使用微软官方 Minecraft 公共客户端 ID，授权页显示 “Minecraft”，登录走系统浏览器 + 一次性代码，不使用启动器内嵌窗口。
              若想显示自己的应用名，需在 Azure 注册应用：账户类型选「个人 Microsoft 账户」，
              开启「允许公共客户端流」，回调填 <code>http://localhost:29111/auth-response</code>，再把客户端 ID 填到这里。
            </div>
          </div>
        </div>
      </details>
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
  $('#cfg-weather-geo').onclick = async () => {
    const coords = await deviceCoords();
    if (!coords) { toast('浏览器定位不可用，请填写城市名', 5000); return; }
    try {
      const w = await invoke('current_weather_at', { latitude: coords.latitude, longitude: coords.longitude });
      lastAutoWeather = { kind: normalizeWeatherKind(w.kind), label: w.label || '', place: w.place || '当前位置', at: Date.now() };
      await applyBackground();
      toast(`当前位置天气：${lastAutoWeather.place} · ${lastAutoWeather.label}`, 5000);
      render();
    } catch (err) {
      toast(typeof err === 'string' ? err : (err && err.message) || '天气读取失败', 6000);
    }
  };
  $('#cfg-file-threads').oninput = syncThreadTotal;
  $('#cfg-task-threads').oninput = syncThreadTotal;
  syncThreadTotal();

  const langSelect = $('#cfg-language');
  if (langSelect && window.LauncherI18n) {
    langSelect.onchange = () => {
      window.LauncherI18n.setSetting(langSelect.value);
      render();
      toast(window.LauncherI18n.t('已切换界面语言'));
      requestAnimationFrame(() => {
        const sel = document.getElementById('cfg-language');
        if (sel) sel.focus();
      });
    };
  }

  const checkBtn = $('#cfg-check-update');
  if (checkBtn) checkBtn.onclick = () => checkLauncherUpdate(true, checkBtn);
  $('#cfg-save').onclick = async () => {
    const fileThreads = Number($('#cfg-file-threads').value);
    const taskThreads = Number($('#cfg-task-threads').value);
    const minMem = Number($('#cfg-minmem').value);
    const maxMem = Number($('#cfg-maxmem').value);
    if (!Number.isInteger(fileThreads) || fileThreads < 1 || fileThreads > 256) { toast('单文件分片线程数需为 1–256 的整数'); return; }
    if (!Number.isInteger(taskThreads) || taskThreads < 1 || taskThreads > 256) { toast('多文件并发线程数需为 1–256 的整数'); return; }
    if (!Number.isInteger(minMem) || minMem < 0 || !Number.isInteger(maxMem) || maxMem <= 0) { toast('初始内存需为不小于 0 的整数，最大内存需为正整数 MB'); return; }
    if (minMem > maxMem) { toast('初始内存不能大于最大内存'); return; }
    const extraDirs = [...new Set($('#cfg-extra-dirs').value
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean))];
    const next = {
      ...state.config,
      download_threads: taskThreads,
      download_file_threads: fileThreads,
      download_task_threads: taskThreads,
      prefer_bmclapi: $('#cfg-prefer-bmclapi').checked,
      min_memory_mb: minMem,
      max_memory_mb: maxMem,
      jvm_args: $('#cfg-jvm').value,
      weather: $('#cfg-weather').value,
      weather_city: $('#cfg-weather-city').value.trim(),
      // 版本隔离固定开启，设置页不再提供关闭入口。
      version_isolation: true,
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

/* ---------------- 游戏优化页 ---------------- */
// 三个一键档位：同时决定 JVM 预设与游戏内渲染预设。
const OPT_PRESET_CARDS = [
  {
    key: 'balanced', jvm: 'balanced', game: 'balanced',
    label: '均衡（推荐）', desc: '视距 10 · 粒子减少 · 保留阴影与平滑光照',
    jvmNote: 'G1 · 50ms 停顿目标',
  },
  {
    key: 'performance', jvm: 'performance', game: 'performance',
    label: '性能优先', desc: '视距 6 · 粒子最少 · 流畅画质 · 关阴影',
    jvmNote: 'G1 · 30ms 停顿目标',
  },
  {
    key: 'lowmem', jvm: 'lowmem', game: 'performance',
    label: '低内存', desc: '视距 6 · 粒子最少 · 关阴影；JVM 空闲时把内存还给系统',
    jvmNote: 'G1 · 空闲 60 秒回收 + 堆收缩',
  },
  {
    key: 'extreme', jvm: 'extreme', game: 'performance',
    label: '极致帧数', desc: '最省资源的画面 + 最激进的 JVM 调优',
    jvmNote: 'G1 · 20ms 停顿目标',
  },
];

const OPT_PARTICLES = [['all', '全部'], ['decreased', '减少'], ['minimal', '最少']];
const OPT_GRAPHICS = [['fancy', '精致'], ['fast', '流畅'], ['fabulous', '极佳（吃显卡）']];
const OPT_CLOUDS = [['fancy', '精细'], ['fast', '快速'], ['off', '关闭']];
const OPT_FPS = [30, 60, 90, 120, 144, 165, 240, 260];
const OPT_PRESET_NAMES = {
  performance: '性能优先', balanced: '均衡', quality: '画质优先', custom: '自定义',
};
const OPT_GROUP_LABELS = {
  render: '渲染', logic: '逻辑 / CPU', memory: '内存', network: '网络',
  misc: '综合', startup: '启动', advanced: '进阶',
};
const OPT_STATUS_LABELS = {
  installed: '已安装', available: '可安装', incompatible: '当前版本不适用', unavailable: '查询失败',
};

function optGroupTag(group) {
  return `<span class="opt-chip">${esc(OPT_GROUP_LABELS[group] || group)}</span>`;
}

// 每隔多少毫秒把滑块的数字同步到右侧文字。
function optBindRange(id, fmt) {
  const input = document.getElementById(id);
  const label = document.getElementById(id + '-val');
  if (!input || !label) return;
  const sync = () => { label.textContent = fmt(input.value); };
  input.oninput = sync;
  sync();
}

// 应用/微调后只把最新状态同步回控件，避免整页重绘又去查一遍 Modrinth。
function optSyncControls(st) {
  if (!st) return;
  const ranges = { 'opt-rd': st.renderDistance, 'opt-sim': st.simulationDistance, 'opt-biome': st.biomeBlend, 'opt-edist': st.entityDistance };
  Object.entries(ranges).forEach(([id, v]) => {
    const el = document.getElementById(id);
    if (!el || v === null || v === undefined) return;
    el.value = v;
    el.dispatchEvent(new Event('input'));
  });
  const selects = {
    'opt-fps': st.maxFps, 'opt-particles': st.particles,
    'opt-graphics': st.graphics, 'opt-clouds': st.clouds,
  };
  Object.entries(selects).forEach(([id, v]) => {
    const el = document.getElementById(id);
    if (!el || v === null || v === undefined) return;
    if ([...el.options].some((o) => o.value === String(v))) el.value = String(v);
  });
  const checks = { 'opt-shadows': st.entityShadows, 'opt-ao': st.smoothLighting, 'opt-vsync': st.vsync };
  Object.entries(checks).forEach(([id, v]) => {
    const el = document.getElementById(id);
    if (el && v !== null && v !== undefined) el.checked = !!v;
  });
}

function optSetActivePreset(key) {
  document.querySelectorAll('[data-opt-preset]').forEach((btn) => {
    btn.classList.toggle('active', btn.dataset.optPreset === key);
  });
}

async function renderOptimize(view) {
  const instances = state.localVersions || [];
  const id = state.selectedInstance;

  if (!id || !instances.some((v) => v.id === id)) {
    view.innerHTML = `
      <div class="card form-grid">
        <h3>游戏优化</h3>
        <div class="dim">还没有可优化的实例。先到「启动」页下载或添加一个游戏版本，再回来调整。</div>
      </div>`;
    return;
  }

  view.innerHTML = `<div class="card"><div class="loading-text">正在读取硬件信息与性能模组版本…</div></div>`;
  let ov;
  try {
    ov = await call('get_optimize_overview', { instanceId: id });
  } catch (_) {
    return;
  }
  // 页面异步加载完成前用户可能已切到别的页，避免把内容写回错误的视图。
  if (state.view !== 'optimize') return;
  state.optimizeOverview = ov;

  const hw = ov.hardware || {};
  const g = ov.game || {};
  const memGb = ((Number(hw.totalMemoryMb) || 0) / 1024).toFixed(0);
  const instanceOptions = instances.map((v) => `
      <option value="${esc(v.id)}" ${v.id === id ? 'selected' : ''}>${esc(v.name)} · ${esc(v.loader || 'Vanilla')} ${esc(v.mcVersion || '')}</option>
    `).join('');

  const activePreset = (ov.preset === 'performance' && ov.gamePreset === 'performance')
    ? 'performance'
    : (ov.preset === 'extreme') ? 'extreme'
      : (ov.preset === 'lowmem') ? 'lowmem'
        : (ov.preset === 'balanced') ? 'balanced' : '';

  const rd = g.renderDistance ?? 10;
  const sim = g.simulationDistance ?? 8;
  const fps = g.maxFps ?? 120;
  const biome = g.biomeBlend ?? 2;
  const edist = g.entityDistance ?? 1;

  const fpsOptions = OPT_FPS.includes(fps) ? OPT_FPS : [...OPT_FPS, fps].sort((a, b) => a - b);
  const modsAvailable = (ov.mods || []).filter((m) => m.status === 'available');
  const installedCount = (ov.mods || []).filter((m) => m.status === 'installed').length;

  const presetCards = OPT_PRESET_CARDS.map((card) => `
      <button class="opt-preset ${activePreset === card.key ? 'active' : ''}" data-opt-preset="${card.key}" type="button">
        <b>${esc(card.label)}</b>
        <span>${esc(card.desc)}</span>
        <span class="opt-preset-jvm">${esc(card.jvmNote)}</span>
      </button>`).join('');

  const modRows = (ov.mods || []).length
    ? (ov.mods || []).map((m) => `
      <div class="opt-mod">
        <input type="checkbox" class="opt-mod-check" data-mod="${esc(m.slug)}"
          ${m.status === 'available' ? (m.advanced ? '' : 'checked') : 'disabled'}
          title="${m.status === 'available' ? '勾选后点「安装缺失项」' : esc(OPT_STATUS_LABELS[m.status] || m.status)}" />
        <div class="opt-mod-main">
          <div class="opt-mod-title">
            ${esc(m.name)}
            <span class="opt-status ${esc(m.status)}">${esc(OPT_STATUS_LABELS[m.status] || m.status)}</span>
            ${optGroupTag(m.group)}
            ${m.advanced ? '<span class="opt-chip opt-chip-warn">进阶</span>' : ''}
          </div>
          <div class="opt-mod-sub">${esc(m.summary)}</div>
          <div class="opt-mod-sub">
            ${m.status === 'installed' ? `文件：${esc(m.installedFile || '已在 mods 目录')}`
              : m.status === 'available' ? `版本：${esc(m.versionName)}${m.size ? ` · ${(m.size / 1024 / 1024).toFixed(1)}MB` : ''} · 支持 ${esc(m.loaders)}`
                : esc(m.versionName || '')}
          </div>
        </div>
        ${m.status === 'available'
          ? `<button class="btn secondary btn-sm" data-opt-install="${esc(m.slug)}" type="button">安装</button>`
          : ''}
      </div>`).join('')
    : '<div class="dim">当前加载器没有可用的性能模组清单。原版需要先装 Fabric，Forge 整合包可装铈 / 镭。</div>';

  const advice = (ov.advice || []).length
    ? ov.advice.map((tip, i) => `<div class="opt-advice"><span class="opt-advice-no">${i + 1}</span><span>${esc(tip)}</span></div>`).join('')
    : '<div class="dim">当前配置看起来没有明显问题。</div>';

  view.innerHTML = `
    <div class="opt-layout">
      <div class="opt-col">
        <div class="card">
          <h3>游戏优化</h3>
          <div class="field">
            <label>优化哪个实例</label>
            <select id="opt-instance">${instanceOptions}</select>
            <div class="dim">优化项按实例生效：画面设置写进该实例的 options.txt，JVM 参数对所有实例共用。</div>
          </div>
          <div class="opt-hw">
            <span class="opt-hw-item">CPU ${esc(hw.cpuCores ?? '—')} 核</span>
            <span class="opt-hw-item">内存 ${esc(memGb)}GB</span>
            <span class="opt-hw-item">MC ${esc(ov.mcVersion || '—')}</span>
            <span class="opt-hw-item">${esc(ov.loader || 'Vanilla')}</span>
            <span class="opt-hw-item">Java ${ov.javaMajor ? esc(ov.javaMajor) : '未检测'}${hw.javaMajors && hw.javaMajors.length ? `（已装 ${hw.javaMajors.map((m) => esc(m)).join('/')}）` : ''}</span>
            <span class="opt-hw-item">内存 ${ov.minMemoryMb > 0 ? `${esc(ov.minMemoryMb)}–` : '按需 · 最大 '}${esc(ov.maxMemoryMb)}MB</span>
          </div>
          <div class="field" style="margin-top:12px;">
            <label>一键优化</label>
            <div class="opt-preset-row" id="opt-preset-row">${presetCards}</div>
            <div class="dim">会同时写入 JVM 参数和该实例的画面设置；点一次即可，之后可在下面单独微调。</div>
          </div>
        </div>

        <div class="card">
          <h3>JVM 调优</h3>
          <div class="row">
            <div class="field" style="flex:1;">
              <label>调优档位</label>
              <select id="opt-jvm-preset">
                <option value="off" ${ov.preset === 'off' ? 'selected' : ''}>关闭（完全用自定义参数）</option>
                <option value="balanced" ${ov.preset === 'balanced' ? 'selected' : ''}>均衡（HMCL 同款 G1 参数）</option>
                <option value="performance" ${ov.preset === 'performance' ? 'selected' : ''}>性能优先</option>
                <option value="lowmem" ${ov.preset === 'lowmem' ? 'selected' : ''}>低内存（空闲时把堆还给系统）</option>
                <option value="extreme" ${ov.preset === 'extreme' ? 'selected' : ''}>极致低延迟</option>
              </select>
            </div>
            <div class="field" style="flex:1;">
              <label>垃圾回收器</label>
              <select id="opt-jvm-gc">
                <option value="auto" ${ov.gc === 'auto' ? 'selected' : ''}>自动（统一 G1，最省内存）</option>
                <option value="g1" ${ov.gc === 'g1' ? 'selected' : ''}>G1（通用，Java 8+）</option>
                <option value="zgc" ${ov.gc === 'zgc' ? 'selected' : ''}>ZGC（Java 15+，停顿低，但更占内存）</option>
                <option value="serial" ${ov.gc === 'serial' ? 'selected' : ''}>Serial（低配 / 小内存）</option>
              </select>
            </div>
          </div>
          <label class="check-row" style="margin-top:10px;">
            <input type="checkbox" id="opt-pretouch" ${ov.preTouch ? 'checked' : ''} />
            <span>预触碰堆内存（<code>-XX:+AlwaysPreTouch</code>）：启动快一点，但会把整个堆都占进物理内存；想压低内存占用时不要勾</span>
          </label>
          <div class="field" style="margin-top:12px;">
            <label>本实例启动时会追加的参数</label>
            <div class="opt-code" id="opt-jvm-preview">${esc((ov.jvmArgs || []).join(' ') || '（不追加参数）')}</div>
            <div class="dim" id="opt-jvm-hint">Java ${ov.javaMajor || '?'} · 这些参数排在自定义 JVM 参数之前，同名参数以你填写的为准。${ov.minMemoryMb > 0 ? `当前固定了初始堆 ${esc(ov.minMemoryMb)}MB，空闲内存降不下来；到设置里把「初始内存」改成 0 即可按需分配。` : '初始堆为按需分配（不传 -Xms），游戏空闲时内存可以降下来。'}</div>
          </div>
          <div class="row" style="margin-top:10px;">
            <button class="btn" id="opt-jvm-save" style="width:auto;">保存 JVM 设置</button>
            <span class="dim">修改后对下一次启动生效，不需要重启启动器。</span>
          </div>
        </div>

        <div class="card">
          <h3>游戏内画面设置</h3>
          <div class="field">
            <label>视距（区块）</label>
            <div class="opt-slider-row">
              <input type="range" id="opt-rd" min="2" max="32" step="1" value="${esc(rd)}" />
              <span class="opt-val" id="opt-rd-val"></span>
            </div>
          </div>
          <div class="field">
            <label>模拟距离（1.18+，决定实体与方块刻的活跃范围）</label>
            <div class="opt-slider-row">
              <input type="range" id="opt-sim" min="3" max="32" step="1" value="${esc(sim)}" />
              <span class="opt-val" id="opt-sim-val"></span>
            </div>
          </div>
          <div class="row">
            <div class="field" style="flex:1;">
              <label>帧率上限</label>
              <select id="opt-fps">${fpsOptions.map((v) => `<option value="${v}" ${v === fps ? 'selected' : ''}>${v >= 260 ? '无限制（260）' : v}</option>`).join('')}</select>
            </div>
            <div class="field" style="flex:1;">
              <label>粒子效果</label>
              <select id="opt-particles">${OPT_PARTICLES.map(([v, label]) => `<option value="${v}" ${(g.particles || 'all') === v ? 'selected' : ''}>${label}</option>`).join('')}</select>
            </div>
          </div>
          <div class="row">
            <div class="field" style="flex:1;">
              <label>图形模式</label>
              <select id="opt-graphics">${OPT_GRAPHICS.map(([v, label]) => `<option value="${v}" ${(g.graphics || 'fancy') === v ? 'selected' : ''}>${label}</option>`).join('')}</select>
            </div>
            <div class="field" style="flex:1;">
              <label>云</label>
              <select id="opt-clouds">${OPT_CLOUDS.map(([v, label]) => `<option value="${v}" ${(g.clouds || 'fancy') === v ? 'selected' : ''}>${label}</option>`).join('')}</select>
            </div>
          </div>
          <div class="field">
            <label>生物群系混合范围</label>
            <div class="opt-slider-row">
              <input type="range" id="opt-biome" min="0" max="7" step="1" value="${esc(biome)}" />
              <span class="opt-val" id="opt-biome-val"></span>
            </div>
          </div>
          <div class="field">
            <label>实体渲染距离倍率</label>
            <div class="opt-slider-row">
              <input type="range" id="opt-edist" min="0.5" max="1.5" step="0.05" value="${esc(edist)}" />
              <span class="opt-val" id="opt-edist-val"></span>
            </div>
          </div>
          <label class="check-row">
            <input type="checkbox" id="opt-shadows" ${g.entityShadows ? 'checked' : ''} />
            <span>实体阴影</span>
          </label>
          <label class="check-row">
            <input type="checkbox" id="opt-ao" ${g.smoothLighting ? 'checked' : ''} />
            <span>平滑光照（关闭后夜景更生硬，但省性能）</span>
          </label>
          <label class="check-row">
            <input type="checkbox" id="opt-vsync" ${g.vsync ? 'checked' : ''} />
            <span>垂直同步</span>
          </label>
          <label class="check-row" style="margin-top:6px;">
            <input type="checkbox" id="opt-game-auto" ${ov.gameAuto ? 'checked' : ''} />
            <span>每次启动前自动把这组画面设置写回 options.txt（会覆盖游戏内手动改动）</span>
          </label>
          <div class="row" style="margin-top:12px;">
            <button class="btn" id="opt-game-apply" style="width:auto;">应用画面设置</button>
            <button class="btn secondary" id="opt-game-restore" style="width:auto;">恢复优化前的备份</button>
          </div>
          <div class="dim" id="opt-game-hint">
            ${g.fileExists
              ? `当前画面档位：${esc(OPT_PRESET_NAMES[g.preset] || '自定义')}。${g.backupExists ? '原文件已备份为 options.txt.mcw-bak。' : '首次应用会把原文件备份成 options.txt.mcw-bak。'}`
              : '该实例还没启动过，没有 options.txt；现在应用会先生成一份，游戏首次启动后自动补全其余选项。'}
          </div>
        </div>
      </div>

      <div class="opt-col">
        <div class="card">
          <h3>性能模组</h3>
          <div class="dim" style="margin-bottom:10px;">
            已安装 ${esc(installedCount)} 项，可安装 ${esc(modsAvailable.length)} 项。依赖会由内容接口自动补齐。
          </div>
          <div class="row" style="margin-bottom:10px;">
            <button class="btn" id="opt-mods-install" style="width:auto;" ${modsAvailable.length ? '' : 'disabled'}>
              安装缺失项（${esc(modsAvailable.length)}）
            </button>
            <button class="btn secondary" id="opt-mods-refresh" style="width:auto;">重新检查</button>
          </div>
          <div class="entry-list" id="opt-mod-list">${modRows}</div>
        </div>

        <div class="card">
          <h3>针对本机的建议</h3>
          <div class="opt-advice-list">${advice}</div>
        </div>
      </div>
    </div>`;

  /* ---- 交互 ---- */
  optBindRange('opt-rd', (v) => `${v} 区块`);
  optBindRange('opt-sim', (v) => `${v} 区块`);
  optBindRange('opt-biome', (v) => (Number(v) === 0 ? '关闭' : `${v}×${v}`));
  optBindRange('opt-edist', (v) => `${Number(v).toFixed(2)}×`);

  document.getElementById('opt-instance').onchange = (e) => {
    state.selectedInstance = e.target.value;
    render();
  };

  const refreshJvmPreview = async () => {
    const preset = document.getElementById('opt-jvm-preset').value;
    const gc = document.getElementById('opt-jvm-gc').value;
    const preTouch = document.getElementById('opt-pretouch').checked;
    try {
      const args = await call('preview_optimize_args', {
        preset, gc, preTouch, javaMajor: Number(ov.javaMajor) || 17,
      });
      const box = document.getElementById('opt-jvm-preview');
      if (box) box.textContent = args.length ? args.join(' ') : '（不追加参数）';
    } catch (_) { /* 预览失败不影响保存 */ }
  };
  ['opt-jvm-preset', 'opt-jvm-gc', 'opt-pretouch'].forEach((key) => {
    const el = document.getElementById(key);
    if (el) el.onchange = refreshJvmPreview;
  });

  // 保存/应用之后只同步控件，避免整页重绘再去查一次 Modrinth。
  const syncTuning = async (presetKey) => {
    try {
      const st = await call('get_game_tuning', { versionId: id });
      optSyncControls(st);
      optSetActivePreset(presetKey || (st.preset === 'custom' ? '' : st.preset));
      await refreshJvmPreview();
    } catch (_) { /* 同步失败不影响已保存的结果 */ }
  };

  document.getElementById('opt-jvm-save').onclick = async (e) => {
    const btn = e.currentTarget;
    btn.disabled = true;
    const next = {
      ...state.config,
      optimize_preset: document.getElementById('opt-jvm-preset').value,
      optimize_gc: document.getElementById('opt-jvm-gc').value,
      optimize_pre_touch: document.getElementById('opt-pretouch').checked,
    };
    try {
      await call('save_config', { config: next });
      state.config = await call('get_config');
      toast('JVM 优化设置已保存，下次启动生效');
      await refreshJvmPreview();
    } catch (_) {
      btn.disabled = false;
    }
  };

  const saveGameAuto = async (checked) => {
    const next = { ...state.config, optimize_game_auto: checked };
    try {
      await call('save_config', { config: next });
      state.config = await call('get_config');
      toast(checked ? '已开启：每次启动前自动应用画面设置' : '已关闭自动应用');
    } catch (_) { /* 已提示 */ }
  };
  document.getElementById('opt-game-auto').onchange = (e) => saveGameAuto(e.target.checked);

  document.getElementById('opt-game-apply').onclick = async (e) => {
    const btn = e.currentTarget;
    btn.disabled = true;
    const tuning = {
      renderDistance: Number(document.getElementById('opt-rd').value),
      simulationDistance: Number(document.getElementById('opt-sim').value),
      maxFps: Number(document.getElementById('opt-fps').value),
      particles: document.getElementById('opt-particles').value,
      graphics: document.getElementById('opt-graphics').value,
      clouds: document.getElementById('opt-clouds').value,
      entityShadows: document.getElementById('opt-shadows').checked,
      smoothLighting: document.getElementById('opt-ao').checked,
      biomeBlend: Number(document.getElementById('opt-biome').value),
      entityDistance: Number(document.getElementById('opt-edist').value),
      vsync: document.getElementById('opt-vsync').checked,
    };
    try {
      const report = await call('apply_game_tuning', { versionId: id, tuning });
      const skipped = (report.skipped || []).length;
      toast(skipped
        ? `画面设置已写入（${skipped} 项该版本不支持，已跳过）`
        : '画面设置已写入，下次进入游戏生效', 5000);
      await syncTuning('');
    } catch (_) {
      btn.disabled = false;
    }
  };

  document.getElementById('opt-game-restore').onclick = async () => {
    try {
      const ok = await call('restore_game_tuning', { versionId: id });
      toast(ok ? '已恢复优化前的 options.txt' : '没有找到备份文件（还没做过画面优化）', 5000);
      if (ok) await syncTuning('');
    } catch (_) { /* 已提示 */ }
  };

  document.getElementById('opt-mods-refresh').onclick = () => render();

  const installMods = async (slugs) => {
    if (!slugs.length) { toast('没有可安装的性能模组'); return; }
    if (state.taskChannels.content) { toast('已有内容正在下载，等它完成后再装'); return; }
    const taskId = startTask('安装性能模组', 'content', `正在安装 ${slugs.length} 个性能模组…`, true);
    try {
      const results = await call('install_perf_mods', { instanceId: id, slugs, taskId });
      const done = (results || []).filter((r) => r.ok).length;
      const failed = (results || []).filter((r) => !r.ok);
      finishTask('content', 100, `已安装 ${done}/${(results || []).length} 个性能模组`, failed.length ? 'failed' : 'done');
      if (failed.length) {
        toast(`有 ${failed.length} 项失败：${failed.slice(0, 3).map((f) => `${f.name}（${f.message}）`).join('；')}`, 9000);
      } else {
        toast(`已安装 ${done} 个性能模组，重启游戏后生效`, 6000);
      }
      render();
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '安装失败';
      finishTask('content', 0, msg, 'failed');
      toast(msg, 8000);
    }
  };

  document.getElementById('opt-mods-install').onclick = () => {
    const checked = [...document.querySelectorAll('.opt-mod-check:checked')]
      .map((el) => el.dataset.mod)
      .filter(Boolean);
    installMods(checked.length ? checked : modsAvailable.map((m) => m.slug));
  };

  document.querySelectorAll('[data-opt-install]').forEach((btn) => {
    btn.onclick = () => installMods([btn.dataset.optInstall]);
  });

  document.querySelectorAll('[data-opt-preset]').forEach((btn) => {
    btn.onclick = async () => {
      const card = OPT_PRESET_CARDS.find((c) => c.key === btn.dataset.optPreset);
      if (!card) return;
      btn.disabled = true;
      try {
        await call('save_config', {
          config: { ...state.config, optimize_preset: card.jvm, optimize_game_preset: card.game },
        });
        state.config = await call('get_config');
        const report = await call('apply_game_tuning_preset', { versionId: id, preset: card.game });
        const skipped = (report.skipped || []).length;
        toast(`已应用「${card.label}」${skipped ? `（${skipped} 项画面设置该版本不支持，已跳过）` : ''}，下次启动生效`, 6000);
        const jvmPreset = document.getElementById('opt-jvm-preset');
        const jvmGc = document.getElementById('opt-jvm-gc');
        if (jvmPreset) jvmPreset.value = card.jvm;
        if (jvmGc && state.config) jvmGc.value = state.config.optimize_gc;
        await syncTuning(card.key);
      } catch (_) {
        btn.disabled = false;
      }
    };
  });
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
        <button class="btn" id="java-dl-25" style="width:auto;">下载 JRE 25</button>
      </div>
      <div class="entry-list" id="java-list"><div class="loading-text">正在检测…</div></div>
    </div>`;

  const refresh = async (force = false) => {
    const list = $('#java-list');
    if (!list) return; // 下载任务开始后已切到后台任务页，Java 页 DOM 不在，避免空引用。
    try {
      const entries = await call(force ? 'refresh_java' : 'detect_java');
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
    if (state.taskChannels.java) { toast('已有 Java 正在下载，请等它完成'); return; }
    const taskId = startTask(`下载 JRE ${major}`, 'java', `正在后台下载 Java ${major} 运行时…`);
    updateTask(taskId, 8, `正在下载 Java ${major}（大文件，耗时取决于网络）`, 'running');
    try {
      await call('download_jre', { major });
      updateTask(taskId, 100, `Java ${major} 下载并解压完成`, 'done');
      delete state.taskChannels.java;
      if (state.activeTask === taskId) state.activeTask = null;
      toast(`Java ${major} 下载完成`, 5000);
      await refresh();
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
      updateTask(taskId, 0, msg, 'failed');
      delete state.taskChannels.java;
      if (state.activeTask === taskId) state.activeTask = null;
      toast(msg, 8000);
    }
  };
  $('#java-dl-8').onclick = dl(8);
  $('#java-dl-17').onclick = dl(17);
  $('#java-dl-21').onclick = dl(21);
  $('#java-dl-25').onclick = dl(25);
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
        <input type="password" id="ai-key" placeholder="${c.ai_key_set ? '已加密保存，留空保持不变' : 'sk-…'}" value="" autocomplete="new-password" />
        <div class="dim" style="margin-top:6px;">${c.ai_key_set ? '密钥已用 AES-256-GCM 加密保存在本机，不会回传到页面；输入新值可替换。' : '密钥只保存在本机，使用 AES-256-GCM 加密，不上传。'}</div>
      </div>
      <div class="field">
        <label>模型名</label>
        <input type="text" id="ai-model" placeholder="gpt-4o-mini" value="${esc(c.ai_model || '')}" />
      </div>
      <button class="btn" id="ai-save" style="width:auto;">保存配置</button>
      <div class="field">
        <label>启动器 AI 助手</label>
        <div class="dim" style="margin-bottom:6px;">可以直接让 AI 操作启动器，例如：下载模组 钠 / 安装 Fabric / 启动游戏 / 管理实例内容 / 下载游戏 1.20.1。</div>
        <div class="row" style="flex-wrap:wrap;margin-bottom:8px;">
          <button class="btn secondary btn-sm" data-ai-quick="启动游戏">启动游戏</button>
          <button class="btn secondary btn-sm" data-ai-quick="安装 Fabric">安装 Fabric</button>
          <button class="btn secondary btn-sm" data-ai-quick="下载模组 钠">下载模组 钠</button>
          <button class="btn secondary btn-sm" data-ai-quick="管理实例内容">管理实例内容</button>
          <button class="btn secondary btn-sm" data-ai-quick="列出实例">列出实例</button>
        </div>
        <textarea id="ai-input" placeholder="输入消息…"></textarea>
      </div>
      <div class="row">
        <button class="btn" id="ai-send" style="width:auto;">发送</button>
      </div>
      <div class="entry-list" id="ai-log">${state.aiLog.map((m) => `
        <div class="entry"><div class="entry-main"><div class="entry-title">${m.role === 'me' ? '我' : 'AI'}</div><div class="entry-sub">${esc(m.text)}</div></div></div>`).join('')}</div>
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
    const keyInput = $('#ai-key');
    if (keyInput) {
      keyInput.value = '';
      keyInput.placeholder = '已加密保存，留空保持不变';
    }
    toast('AI 配置已保存');
  };
  $('#ai-send').onclick = sendAi;
  view.querySelectorAll('[data-ai-quick]').forEach((b) => {
    b.onclick = () => { $('#ai-input').value = b.dataset.aiQuick; sendAi(); };
  });
}

function aiPush(role, text) {
  state.aiLog.push({ role, text });
  if (state.aiLog.length > 60) state.aiLog.splice(0, state.aiLog.length - 60);
  const log = $('#ai-log');
  if (log) {
    log.innerHTML += `<div class="entry"><div class="entry-main"><div class="entry-title">${role === 'me' ? '我' : 'AI'}</div><div class="entry-sub">${esc(text)}</div></div></div>`;
    log.scrollTop = log.scrollHeight;
  }
}

function selectedInstance() {
  return state.localVersions.find((v) => v.id === state.selectedInstance) || null;
}

// AI 的本地启动器操作：不依赖外部大模型也能执行下载 / 安装 / 启动。
// 返回字符串表示已处理；返回 null 表示交给普通 AI 对话。
async function runLauncherCommand(raw) {
  const text = raw.trim();
  const lower = text.toLowerCase();

  if (/^(启动|启动游戏|开始游戏|打开游戏)$/.test(text) || lower === 'launch') {
    if (!state.selectedInstance) return '请先在启动页选择一个实例，再让我启动。';
    launchSelected();
    return '已开始启动游戏，启动进度会显示在启动页和后台任务里。';
  }
  if (/(列出|查看).*(实例|版本)|实例列表/.test(text)) {
    if (!state.localVersions.length) return '本启动器还没有实例，可以先让我下载游戏或安装加载器。';
    return '本机实例：\n' + state.localVersions.map((v) => `· ${v.name}（MC ${v.mc_version} · ${v.loader}${v.loader_version ? ' ' + v.loader_version : ''}）`).join('\n');
  }
  if (/(管理|打开).*(实例内容|模组管理|内容管理)/.test(text)) {
    if (!state.selectedInstance) return '请先选择一个实例。';
    openContentManager(state.selectedInstance);
    return '已打开当前实例的内容管理。';
  }
  if (/(打开|进入).*(实例管理)/.test(text)) {
    openInstanceManager();
    return '已打开实例管理。';
  }
  if (/(打开|进入).*(设置|启动器设置)/.test(text)) {
    switchView('settings');
    return '已打开启动器设置。';
  }
  if (/(打开|进入).*(后台任务|任务列表)/.test(text)) {
    switchView('tasks');
    return '已打开后台任务列表。';
  }

  // 下载 / 安装内容：下载模组 钠；安装光影 Complementary；下载模组 钠到本地。
  const contentMatch = text.match(/(?:下载|安装|添加)\s*(模组|资源包|光影|存档|整合包)\s*[：:]?\s*(.+)?/);
  if (contentMatch) {
    const kindMap = { 模组: 'mod', 资源包: 'resourcepack', 光影: 'shader', 存档: 'world', 整合包: 'modpack' };
    const kind = kindMap[contentMatch[1]];
    const rawQuery = (contentMatch[2] || '').trim();
    const toLocal = /(?:到|至|存到|保存到)\s*本地/.test(rawQuery) || /(?:到|至|存到|保存到)\s*本地/.test(text);
    const query = rawQuery.replace(/(?:到|至|存到|保存到)\s*本地(?:目录)?[。！!]?$/,'').trim();
    if (!query) return `请告诉我要下载的${contentMatch[1]}名称，例如：下载模组 钠${toLocal ? ' 到本地' : ''}。`;
    const inst = selectedInstance();
    if (!inst && !toLocal) return '请先在启动页选择一个实例；如果要直接存到本地，请说“下载模组 名称 到本地”。';
    let targetMc = inst ? inst.mc_version : '';
    if (!targetMc) {
      try {
        const manifest = await call('get_manifest');
        targetMc = (manifest.find((v) => v.version_type === 'release') || manifest[0] || {}).id || '';
      } catch (_) { /* 查不到就按无版本限制继续 */ }
    }
    // Modrinth 的标题以英文为主，中文俗称直接搜会命中“汉化模组”之类的项目。
    // 这里只做少量确定的别名映射，其余关键词仍按用户原文搜索。
    const modAliases = { '钠': 'sodium', '锂': 'lithium', '碘': 'iodine', '钠离子': 'sodium' };
    const searchQuery = kind === 'mod' ? (modAliases[query.toLowerCase()] || query) : query;
    try {
      const entries = await call('search_content', {
        kind, query: searchQuery, loader: (kind === 'mod' && inst && inst.loader !== 'Vanilla') ? inst.loader : '', source: 'modrinth',
        requestKey: 'ai-content',
      });
      const entry = entries[0];
      if (!entry) return `没有搜到「${query}」相关的${contentMatch[1]}。`;
      const versions = await call('content_versions', {
        projectId: entry.project_id, source: 'modrinth', kind,
        mcVersion: targetMc, loader: inst ? (inst.loader || '') : '',
      });
      const ver = versions.find((v) => v.compatible) || versions[0];
      if (!ver) return `「${entry.title || query}」没有可下载的版本。`;
      if (state.taskChannels.content) return '已有内容正在下载，请等它完成再继续。';
      const title = entry.title || query;
      const verb = toLocal ? '下载到本地' : '下载';
      const targetText = toLocal ? '本地（确认后选择保存位置）' : `实例「${inst.name}」`;
      const ok = await askConfirm(
        'AI 请求下载内容',
        `AI 准备把「${title}」的 ${ver.file_name || '文件'} ${verb}到${targetText}。\n\n这是会写入磁盘的操作，请确认来源和版本无误。`,
        '确认下载',
      );
      if (!ok) return '已取消这次下载。';
      let savePath = '';
      if (toLocal) {
        savePath = await pickLocalSavePath({
          title: `保存${contentMatch[1]}到本地`,
          defaultName: defaultContentFileName(kind, ver, title),
          kind,
        });
        if (!savePath) return '已取消这次下载。';
      }
      const taskTitle = toLocal ? `下载${contentMatch[1]}到本地 ${title}` : `下载${contentMatch[1]} ${title}`;
      const taskId = startTask(taskTitle, 'content', toLocal ? `已选择保存位置：${savePath}` : '正在解析下载地址…', true);
      const params = { projectId: entry.project_id, versionId: ver.version_id, kind, source: 'modrinth' };
      const request = toLocal
        ? call('download_content_export', { ...params, taskId, savePath })
        : call('download_content', { ...params, instanceId: inst.id, taskId });
      request.then((result) => {
        const detail = toLocal ? `已保存到本地：${result}` : `已安装到 ${inst.name}`;
        updateTask(taskId, 100, detail, 'done');
        delete state.taskChannels.content;
        toast(toLocal ? `${contentMatch[1]}已保存到本地` : `${contentMatch[1]}已下载：${title}`, 5000);
      }).catch((err) => {
        const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
        updateTask(taskId, 0, msg, 'failed');
        delete state.taskChannels.content;
        toast(msg, 8000);
      });
      return `已开始${verb}「${title}」的 ${ver.file_name || '文件'}，进度在后台任务列表。`;
    } catch (err) {
      return typeof err === 'string' ? err : (err && err.message) || '搜索失败';
    }
  }

  // 安装加载器：安装 Fabric / 安装 Forge 47.2.19。
  const loaderMatch = text.match(/(?:安装|下载)\s*(fabric|quilt|forge|neoforge|liteloader)(?:\s*([0-9][\w.+-]*))?/i);
  if (loaderMatch) {
    const type = loaderMatch[1].toLowerCase();
    const explicitVersion = loaderMatch[2] || '';
    const inst = selectedInstance();
    let mc = inst ? inst.mc_version : '';
    if (!mc) {
      try {
        const manifest = await call('get_manifest');
        mc = (manifest.find((v) => v.version_type === 'release') || manifest[0] || {}).id || '';
      } catch (_) { /* 下面统一提示 */ }
    }
    if (!mc) return '没有可用的游戏版本，请先在下载页下载一个游戏版本。';
    try {
      let version = explicitVersion;
      if (!version) {
        const list = await call('list_loader', { loader: type, mcVersion: mc });
        const first = list.find((v) => v.stable) || list[0];
        if (!first) return `${type} 没有适用于 MC ${mc} 的版本。`;
        version = first.version;
      }
      const ok = await askConfirm(
        'AI 请求安装加载器',
        `AI 准备在 MC ${mc} 上安装 ${type} ${version}。\n\n安装会写入游戏实例的版本文件，请确认加载器和版本匹配。`,
        '确认安装',
      );
      if (!ok) return '已取消这次加载器安装。';
      installLoader(type, mc, version, null);
      return `已开始安装 ${type} ${version}（MC ${mc}）；只下载加载器必要文件，首次启动再补齐资源。`;
    } catch (err) {
      return typeof err === 'string' ? err : (err && err.message) || '加载器版本查询失败';
    }
  }

  // 下载游戏版本：下载游戏 1.20.1。
  const gameMatch = text.match(/(?:下载|安装|获取)\s*(?:游戏|原版|版本)\s*[：:]?\s*(1\.[0-9]+(?:\.[0-9]+)?)/);
  if (gameMatch) {
    const ok = await askConfirm(
      'AI 请求下载游戏',
      `AI 准备下载 Minecraft ${gameMatch[1]} 到新的独立实例目录，不会覆盖现有实例。\n\n下载会占用磁盘空间并写入版本文件。`,
      '确认下载',
    );
    if (!ok) return '已取消这次下载。';
    downloadVersion(gameMatch[1]);
    return `已开始下载 Minecraft ${gameMatch[1]}，进度在后台任务列表。`;
  }

  // 设置天气城市：天气城市设为永州。
  const cityMatch = text.match(/(?:天气城市|定位城市|城市)\s*(?:设为|改成|设置为|是)?\s*([\u4e00-\u9fa5A-Za-z]{2,20})/);
  if (cityMatch) {
    const city = cityMatch[1];
    await call('save_config', { config: { ...state.config, weather: 'auto', weather_city: city } });
    state.config = await call('get_config');
    await applyBackground();
    return `已把天气定位城市设为「${city}」，背景天气会每分钟刷新。`;
  }

  return null;
}

async function sendAi() {
  const input = $('#ai-input');
  const msg = input.value.trim();
  if (!msg) return;
  aiPush('me', msg);
  input.value = '';
  const btn = $('#ai-send');
  if (btn) btn.disabled = true;
  try {
    const localReply = await runLauncherCommand(msg);
    if (localReply !== null) {
      aiPush('ai', localReply);
      toast('AI 已执行启动器操作', 4200);
      return;
    }
    const reply = await call('ai_chat', { message: msg });
    aiPush('ai', reply);
  } catch (err) {
    const text = typeof err === 'string' ? err : (err && err.message) || '回复失败';
    aiPush('ai', text);
  } finally {
    if (btn) btn.disabled = false;
  }
}

/* ---------------- 任务页 ---------------- */
function renderTasks(view) {
  if (view) {
    view.innerHTML = `
      <div class="card">
        <div class="task-page-head">
          <h3>下载 / 安装任务</h3>
          <button class="btn secondary btn-sm" id="task-clear-done">清空已完成</button>
        </div>
        <div class="dim" style="margin-top:4px;">下载期间可以继续浏览其他页面，右下角任务栏会显示实时进度和速度。</div>
        <div class="task-list" id="task-list" style="margin-top:12px;"></div>
      </div>`;
    const clear = document.getElementById('task-clear-done');
    if (clear) {
      clear.onclick = () => {
        state.tasks = state.tasks.filter((t) => t.status === 'running' || t.status === 'queued');
        // 清掉指向已删除任务的通道，避免后续进度更新到空 id。
        for (const [channel, id] of Object.entries(state.taskChannels)) {
          if (!state.tasks.some((t) => t.id === id)) delete state.taskChannels[channel];
        }
        for (const id of Object.keys(state.taskJobs)) {
          if (!state.tasks.some((t) => t.id === id)) delete state.taskJobs[id];
        }
        renderTasks();
        renderTaskDock();
      };
    }
  }
  const box = $('#task-list');
  if (!box) return;
  box.innerHTML = state.tasks.map((t) => {
    const elapsed = t.finishedAt ? t.finishedAt - t.createdAt : Date.now() - t.createdAt;
    const status = t.status === 'done' ? '完成'
      : t.status === 'failed' ? '失败'
        : t.status === 'cancelled' ? '已取消'
          : t.status === 'queued' ? '排队中' : '进行中';
    const byteLine = taskByteLine(t);
    const canCancel = t.status === 'queued' || (t.status === 'running' && t.cancelable);
    const failed = t.status === 'failed';
    const action = canCancel
      ? `<button class="btn secondary btn-sm" data-cancel-task="${esc(t.id)}">${t.status === 'running' ? '取消' : '取消排队'}</button>`
      : (t.status === 'failed' || t.status === 'cancelled')
        ? `<button class="btn secondary btn-sm" data-retry-task="${esc(t.id)}">重试</button>`
        : '';
    return `
    <div class="task ${t.status}">
      <div class="task-head">
        <span>${esc(t.name)}</span>
        <span>${status} ${t.status === 'queued' ? '' : esc(t.progress) + '%'}</span>
      </div>
      <div class="progress"><i style="width:${esc(t.progress)}%"></i></div>
      <div class="task-detail">${esc(t.detail)}</div>
      ${failed ? `<details class="task-error">
        <summary>查看完整失败原因</summary>
        <pre>${esc(t.error || t.detail || '没有更多错误信息')}</pre>
        <button class="btn secondary btn-sm" data-copy-error="${esc(t.id)}">复制错误</button>
      </details>` : ''}
      <div class="task-foot">
        <span>${byteLine ? esc(byteLine) : ''}</span>
        <span>${action || esc(formatDuration(elapsed))}</span>
      </div>
    </div>`;
  }).join('') || '<div class="muted">暂无后台任务</div>';
  box.querySelectorAll('[data-cancel-task]').forEach((btn) => {
    btn.onclick = () => cancelTask(btn.dataset.cancelTask);
  });
  box.querySelectorAll('[data-retry-task]').forEach((btn) => {
    btn.onclick = () => retryTask(btn.dataset.retryTask);
  });
  box.querySelectorAll('[data-copy-error]').forEach((btn) => {
    btn.onclick = async () => {
      const task = state.tasks.find((x) => x.id === btn.dataset.copyError);
      const text = (task && (task.error || task.detail)) || '';
      try {
        await navigator.clipboard.writeText(text);
        toast('失败原因已复制');
      } catch (_) {
        toast('复制失败，可手动选中文本');
      }
    };
  });
}

/* ---------------- 启动器自更新 ---------------- */
// 与 HMCL 的“启动时检查更新”一致：有新版才弹窗，没有新版不打扰用户。
// 更新资产由后端按当前平台选择：AppImage / 裸二进制 / deb / setup.exe / dmg。
async function checkLauncherUpdate(manual = false, trigger = null) {
  if (state.updateChecking) return;
  state.updateChecking = true;
  if (trigger) {
    trigger.disabled = true;
    trigger.textContent = '检查中…';
  }
  try {
    const info = await call('check_launcher_update');
    if (info && info.current_version) state.launcherVersion = info.current_version;
    if (info && info.has_update) {
      showUpdateDialog(info);
    } else if (manual) {
      toast(`已是最新版本 v${(info && info.current_version) || state.launcherVersion || '—'}`);
    }
  } catch (err) {
    // 启动检查静默失败：网络/限流不应影响正常使用。
    if (manual) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '检查更新失败';
      toast(msg, 7000);
    }
  } finally {
    state.updateChecking = false;
    if (trigger) {
      trigger.disabled = false;
      trigger.textContent = '检查更新';
    }
  }
}

// GitHub Release 说明是 Markdown，弹窗里转成简洁的纯文本排版，避免显示 #、** 等原始符号。
function releaseNotesHtml(raw) {
  const notes = String(raw || '').replace(/\r\n/g, '\n').trim();
  if (!notes) return '本次 Release 没有附带更新说明，可到 GitHub Release 页面查看。';
  const lines = notes.split('\n').filter((line, i) => {
    // 前几行里与弹窗标题重复的纯版本标题（如 "## v0.2.2"）不再重复展示。
    if (i > 4) return true;
    return !/^\s*#{1,6}\s*v?\d+(?:\.\d+)*(?:[-+][\w.]+)?\s*$/i.test(line);
  });
  let html = esc(lines.join('\n'));
  html = html.replace(/^#{1,6}\s+(.+)$/gm, '<strong>$1</strong>');
  html = html.replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>');
  html = html.replace(/`([^`\n]+)`/g, '<code>$1</code>');
  html = html.replace(/\[([^\]\n]+)\]\((https?:\/\/[^)\s]+)\)/g, '$1');
  html = html.replace(/^\s*[-*+]\s+/gm, '• ');
  html = html.replace(/\n{3,}/g, '\n\n');
  return html.replace(/\n/g, '<br>');
}

function showUpdateDialog(info) {
  const notesHtml = releaseNotesHtml(info.notes);
  const assetSize = Number(info.asset_size) > 0 ? formatBytes(Number(info.asset_size)) : '';
  const hasAsset = Boolean(info.asset_url);
  const published = (info.published_at || '').slice(0, 10);
  const assetLabel = ({
    appimage: 'AppImage（自动替换并重启）',
    binary: 'Linux 可执行文件（自动替换并重启）',
    deb: 'deb 安装包（退出后调用系统安装）',
    setup: 'Windows 安装程序（静默安装并重启）',
    msi: 'Windows MSI（静默安装并重启）',
    dmg: 'macOS dmg（打开后拖入应用）',
  })[info.asset_kind] || '';
  const mask = document.createElement('div');
  mask.id = 'modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card update-card" style="width:min(620px,94vw);">
      <div class="modal-title">发现新版本 <span style="color:#7fe0c3;">v${esc(info.latest_version)}</span></div>
      <div class="modal-body">
        <div class="update-meta">
          <span>当前版本：v${esc(info.current_version || state.launcherVersion || '—')}</span>
          <span>最新版本：v${esc(info.latest_version)}</span>
          ${published ? `<span>发布时间：${esc(published)}</span>` : ''}
        </div>
        ${assetSize ? `<div class="dim" style="margin-bottom:8px;">更新包：${esc(info.asset_name)} · ${esc(assetSize)}${assetLabel ? ` · ${esc(assetLabel)}` : ''}</div>` : ''}
        <div class="update-notes-title">更新说明</div>
        <div class="update-notes">${notesHtml}</div>
        ${!hasAsset ? '<div class="dim" style="color:#f0a35e;margin-top:8px;">当前平台没有匹配到自动更新资产，将打开 GitHub Release 供你手动下载。</div>' : ''}
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="update-later">稍后</button>
        <button class="btn" id="update-now">${hasAsset ? '更新并重启' : '前往 GitHub 下载'}</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const close = () => closeModal();
  mask.querySelector('#update-later').onclick = close;
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  mask.querySelector('#update-now').onclick = async () => {
    if (!hasAsset) {
      close();
      try {
        await call('open_external_url', { url: info.release_url });
      } catch (err) {
        toast(typeof err === 'string' ? err : (err && err.message) || '打开 Release 页面失败', 6000);
      }
      return;
    }
    if (state.taskChannels.update) {
      toast('正在下载启动器更新，请稍候');
      return;
    }
    const taskId = startTask(`更新启动器 v${info.latest_version}`, 'update', '正在连接 GitHub…');
    close();
    try {
      const path = await call('download_launcher_update', {
        assetUrl: info.asset_url,
        assetName: info.asset_name,
        assetSize: Number(info.asset_size) || 0,
      });
      updateTask(taskId, 96, '更新包已下载，正在替换并重启…', 'running');
      // 后端会启动一个等待当前进程退出的替换脚本，然后退出本进程。
      await call('install_launcher_update', { path, assetKind: info.asset_kind });
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || '更新失败';
      updateTask(taskId, 0, msg, 'failed');
      delete state.taskChannels.update;
      if (state.activeTask === taskId) state.activeTask = null;
      toast(msg, 8000);
    }
  };
}

/* ---------------- 原生文件拖拽 ----------------
 * Tauri 会拦截系统文件拖拽并发出 webview 事件；这里统一接管：
 * - 内容管理弹窗打开时，把文件交给当前分类导入；
 * - 其他场景把 .mrpack/.zip 当作整合包安装。
 * 同时监听 HTML5 drop 作为极少数环境的兜底。
 */
function activeContentDropMask() {
  const mask = document.querySelector('#modal-mask[data-content-instance]');
  return mask && typeof mask.__dropHandler === 'function' ? mask : null;
}

function dropHintText() {
  const mask = activeContentDropMask();
  if (!mask) return '松开鼠标：安装整合包';
  if (mask.dataset.mapManager === '1') return '松开鼠标：导入 .zip / .mcworld 地图存档或世界文件夹';
  const kind = mask.dataset.contentKind;
  if (kind === 'mod') return '松开鼠标：把 .jar 模组导入当前实例';
  if (kind === 'resourcepack') return '松开鼠标：把 .zip 资源包导入当前实例';
  if (kind === 'shader') return '松开鼠标：把 .zip 光影导入当前实例';
  return '这个分类不支持拖拽导入';
}

function showGlobalDropHint() {
  const mask = activeContentDropMask();
  if (mask && mask.dataset.mapManager !== '1' && !['mod', 'resourcepack', 'shader'].includes(mask.dataset.contentKind)) return;
  let hint = document.getElementById('global-drop-hint');
  if (!hint) {
    hint = document.createElement('div');
    hint.id = 'global-drop-hint';
    hint.className = 'global-drop-hint';
    document.body.appendChild(hint);
  }
  hint.textContent = dropHintText();
  hint.classList.remove('hidden');
}

function hideGlobalDropHint() {
  document.getElementById('global-drop-hint')?.classList.add('hidden');
}

async function handleDroppedPaths(paths) {
  hideGlobalDropHint();
  const files = (paths || []).map((p) => String(p || '').trim()).filter(Boolean);
  if (!files.length) {
    toast('没有读取到文件路径，请从系统文件管理器拖入', 6000);
    return;
  }
  const mask = activeContentDropMask();
  if (mask) {
    // 地图管理窗口：zip / mcworld / 世界文件夹都直接交给地图导入，不当作整合包或模组处理。
    if (mask.dataset.mapManager === '1') {
      await mask.__dropHandler(files);
      return;
    }
    // 在模组页拖入整合包时直接切到整合包安装，符合 HMCL “拖哪都能装”的习惯。
    if (mask.dataset.contentKind === 'mod') {
      const pack = files.find((p) => /\.(mrpack|zip)$/i.test(p));
      if (pack) {
        closeModal();
        await previewLocalModpack(pack);
        return;
      }
    }
    await mask.__dropHandler(files);
    return;
  }
  const packs = files.filter((p) => /\.(mrpack|zip)$/i.test(p));
  if (!packs.length) {
    toast('请拖入 .jar 模组，或 .mrpack / .zip 整合包', 7000);
    return;
  }
  if (packs.length > 1) toast('一次只安装一个整合包，已选择第一个', 5000);
  await previewLocalModpack(packs[0]);
}

function setupNativeFileDrop() {
  const tauri = window.__TAURI__ || {};
  let nativeRegistered = false;
  try {
    const webview = tauri.webview?.getCurrentWebview?.();
    if (webview && typeof webview.onDragDropEvent === 'function') {
      webview.onDragDropEvent((event) => {
        const payload = (event && event.payload) || event || {};
        const type = payload.type;
        if (type === 'enter' || type === 'over') showGlobalDropHint();
        else if (type === 'leave') hideGlobalDropHint();
        else if (type === 'drop') {
          hideGlobalDropHint();
          handleDroppedPaths(payload.paths || []);
        }
      });
      nativeRegistered = true;
    }
  } catch (_) { /* 旧版 Tauri 没有 webview API 时走事件总线 */ }

  if (!nativeRegistered && tauri.event?.listen) {
    tauri.event.listen('tauri://drag-enter', showGlobalDropHint).catch(() => {});
    tauri.event.listen('tauri://drag-over', showGlobalDropHint).catch(() => {});
    tauri.event.listen('tauri://drag-leave', hideGlobalDropHint).catch(() => {});
    tauri.event.listen('tauri://drag-drop', (event) => {
      const payload = (event && event.payload) || {};
      hideGlobalDropHint();
      handleDroppedPaths(payload.paths || []);
    }).catch(() => {});
    nativeRegistered = true;
  }

  // 浏览器兜底：只有在没有 Tauri 原生拖拽时才启用，避免同一次拖拽触发两次安装。
  if (nativeRegistered) return;
  window.addEventListener('dragover', (event) => {
    if (event.dataTransfer && [...event.dataTransfer.types].includes('Files')) {
      event.preventDefault();
      showGlobalDropHint();
    }
  });
  window.addEventListener('dragleave', (event) => {
    if (!event.relatedTarget) hideGlobalDropHint();
  });
  window.addEventListener('drop', (event) => {
    if (!event.dataTransfer || !event.dataTransfer.files?.length) return;
    event.preventDefault();
    hideGlobalDropHint();
    const paths = [...event.dataTransfer.files].map((f) => f.path).filter(Boolean);
    handleDroppedPaths(paths);
  });
}


/* ---------------- 独立服务器 ---------------- */
function serverById(id) {
  return (state.servers || []).find((s) => s.id === id) || null;
}

function serverLoaderLabel(loader) {
  return ({ vanilla: '原版', paper: 'Paper', fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', quilt: 'Quilt', custom: '自定义 jar' })[loader] || loader || '原版';
}

function serverStatusText(status) {
  if (!status || !status.running) return '已停止';
  return status.ready ? '运行中 · 已就绪' : '启动中…';
}

function serverTimeText(sec) {
  const n = Number(sec);
  if (!n) return '—';
  try { return new Date(n * 1000).toLocaleString(); } catch (_) { return '—'; }
}

function serverStatusHtml(status) {
  const running = !!(status && status.running);
  const ready = !!(status && status.ready);
  const cls = running ? (ready ? 'online' : 'starting') : 'stopped';
  return `<span class="server-dot ${cls}"></span><span id="srv-status-text">${serverStatusText(status)}</span>`;
}

function stopServerPolling() {
  if (state.serverPoll) {
    clearInterval(state.serverPoll);
    state.serverPoll = null;
  }
}

function startServerPolling() {
  stopServerPolling();
  if (!state.serverSelected || state.view !== 'server') return;
  refreshServerStatus();
  state.serverPoll = setInterval(() => {
    if (state.view !== 'server') { stopServerPolling(); return; }
    refreshServerStatus();
  }, 2000);
}

async function refreshServerStatus() {
  const id = state.serverSelected;
  if (!id) return;
  try {
    const status = await invoke('get_server_status', { id });
    if (state.serverSelected !== id) return;
    const prevReady = !!(state.serverStatus && state.serverStatus.ready);
    const prevRunning = !!(state.serverStatus && state.serverStatus.running);
    state.serverStatus = status;
    const item = serverById(id);
    if (item) item.status = status;
    if (status.ready && !state.serverWasReady) {
      state.serverWasReady = true;
      toast('服务器已就绪，可以进入游戏了', 4000);
    }
    if (!status.running) state.serverWasReady = false;
    updateServerStatusUi();
    if (state.serverTab === 'lan' && (status.ready !== prevReady || status.running !== prevRunning)) {
      renderServerTab();
    }
    if (state.serverTab === 'music' && state.view === 'server'
      && (status.ready !== prevReady || status.running !== prevRunning)) {
      refreshServerMusicState(id);
    }
  } catch (_) {
    // 轮询失败不打扰用户；下一次继续。
  }
}

function updateServerStatusUi() {
  const status = state.serverStatus;
  const dot = document.getElementById('srv-status-dot');
  const text = document.getElementById('srv-status-text');
  const players = document.getElementById('srv-players');
  if (dot && text) {
    const cls = status && status.running ? (status.ready ? 'online' : 'starting') : 'stopped';
    dot.className = `server-dot ${cls}`;
    text.textContent = serverStatusText(status);
  }
  if (players) {
    const list = (status && status.players) || [];
    players.textContent = list.length ? `在线玩家 ${list.length}：${list.join('、')}` : '在线玩家 0';
  }
  (state.servers || []).forEach((item) => {
    const itemDot = document.querySelector(`[data-srv-item-dot="${item.id}"]`);
    if (itemDot) {
      const cls = item.status && item.status.running ? (item.status.ready ? 'online' : 'starting') : 'stopped';
      itemDot.className = `server-dot ${cls}`;
    }
    const itemText = document.querySelector(`[data-srv-item-status="${item.id}"]`);
    if (itemText) itemText.textContent = serverStatusText(item.status);
  });
  const running = !!(status && status.running);
  ['srv-start'].forEach((id) => {
    const el = document.getElementById(id);
    if (el) el.disabled = running;
  });
  ['srv-stop', 'srv-kill'].forEach((id) => {
    const el = document.getElementById(id);
    if (el) el.disabled = !running;
  });
  const start = document.getElementById('srv-start');
  if (start) start.textContent = running ? (status.ready ? '运行中' : '启动中…') : '启动服务器';
}

async function loadServers(selectId = '') {
  try {
    const list = await call('list_servers');
    state.servers = list || [];
    state.serverLoaded = true;
    if (selectId) state.serverSelected = selectId;
    if (!serverById(state.serverSelected)) {
      state.serverSelected = state.servers[0]?.id || '';
    }
    const current = serverById(state.serverSelected);
    state.serverStatus = current ? current.status : null;
    state.serverWasReady = !!(state.serverStatus && state.serverStatus.ready);
    state.serverPropsLoaded = false;
    state.serverFilesLoaded = { mods: false, plugins: false };
    state.serverBackupsLoaded = false;
    state.serverPlayersLoaded = false;
    await loadServerConsole(state.serverSelected);
    render();
    startServerPolling();
  } catch (_) {
    state.serverLoaded = true;
    render();
  }
}

async function loadServerConsole(id, limit = 400) {
  if (!id) { state.serverLog = []; return; }
  try {
    state.serverLog = await invoke('get_server_log', { id, limit });
  } catch (_) {
    state.serverLog = [];
  }
}

function serverLogClass(line) {
  const text = String(line ?? '');
  let cls = 'log-line';
  if (/\b(ERROR|FATAL|SEVERE)\b/i.test(text)) cls += ' log-error';
  else if (/\bWARN(ING)?\b/i.test(text)) cls += ' log-warn';
  else if (/joined the game|left the game|<[^>]+>\s/i.test(text)) cls += ' log-player';
  else if (/\bINFO\b/i.test(text)) cls += ' log-info';
  return cls;
}

function serverLogLineHtml(line) {
  const text = String(line ?? '');
  return `<span class="${serverLogClass(text)}">${esc(text)}</span>`;
}

function paintServerConsole(forceBottom = false, rebuild = false) {
  const pre = document.getElementById('server-console');
  if (!pre) return;
  const lines = state.serverLog || [];
  const atBottom = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 24;
  const oldScroll = pre.scrollTop;
  const painted = Number(pre.dataset.lineCount || 0);
  if (rebuild || painted > lines.length) {
    pre.innerHTML = lines.map(serverLogLineHtml).join('\n');
  } else if (painted < lines.length) {
    // 只追加新行，避免每来一行日志都重建最多 1500 行 HTML。
    const frag = document.createDocumentFragment();
    for (let i = painted; i < lines.length; i += 1) {
      if (i > painted) frag.appendChild(document.createTextNode('\n'));
      const span = document.createElement('span');
      span.className = serverLogClass(lines[i]);
      span.textContent = String(lines[i] ?? '');
      frag.appendChild(span);
    }
    pre.appendChild(frag);
  }
  pre.dataset.lineCount = String(lines.length);
  if (forceBottom || (!state.serverLogPaused && atBottom)) {
    pre.scrollTop = pre.scrollHeight;
  } else {
    pre.scrollTop = oldScroll;
  }
}

function appendServerLog(line) {
  if (line == null) return;
  state.serverLog.push(String(line));
  if (state.serverLog.length > 2000) {
    // 一次裁掉 200 行再重建，避免到上限后每行都全量重绘。
    state.serverLog.splice(0, state.serverLog.length - 1800);
    paintServerConsole(false, true);
    return;
  }
  paintServerConsole();
}

function renderServer(view) {
  if (!state.serverLoaded) {
    view.innerHTML = '<div class="card"><div class="loading-text">正在读取服务器列表…</div><div class="loading-bar"></div></div>';
    loadServers();
    return;
  }
  const servers = state.servers || [];
  const current = serverById(state.serverSelected);
  const rows = servers.map((s) => {
    const status = s.status || {};
    const dot = status.running ? (status.ready ? 'online' : 'starting') : 'stopped';
    return `
      <div class="server-item ${s.id === state.serverSelected ? 'selected' : ''}" data-srv-id="${esc(s.id)}">
        <div class="server-item-top">
          <span class="server-dot ${dot}" data-srv-item-dot="${esc(s.id)}"></span>
          <span class="server-item-name">${esc(s.name)}${s.external_dir ? ' <span class="badge-ext">外部</span>' : ''}</span>
        </div>
        <div class="server-item-sub">${esc(s.mc_version)} · ${esc(serverLoaderLabel(s.loader))}${s.loader_version ? ' ' + esc(s.loader_version) : ''}</div>
        <div class="server-item-sub">端口 ${esc(s.port)} · <span data-srv-item-status="${esc(s.id)}">${esc(serverStatusText(status))}</span></div>
      </div>`;
  }).join('');

  view.innerHTML = `
    <div class="server-layout">
      <aside class="card server-side">
        <div class="server-side-head">
          <div>
            <div class="panel-title">服务器</div>
            <div class="muted">独立开服，与游戏实例互不影响</div>
          </div>
          <div style="display:flex;gap:6px;align-items:center;">
            <button class="btn secondary server-new-btn" id="srv-import">导入</button>
            <button class="btn secondary server-new-btn" id="srv-new">新建</button>
          </div>
        </div>
        <div class="server-list">
          ${rows || `<div class="server-empty-small">还没有服务器。<br>点“新建”创建服务端，或点“导入”管理外部已有服务器目录。</div>`}
        </div>
        <div class="server-side-foot">
          <button class="btn secondary" id="srv-refresh">刷新列表</button>
        </div>
      </aside>
      <section class="card server-main" id="server-main">
        ${current ? serverDetailHtml(current) : `<div class="server-empty">
          <div class="server-empty-icon">▣</div>
          <div class="server-empty-title">创建你的第一个服务器</div>
          <div class="muted">支持原版 / Paper / Fabric / Forge / NeoForge / Quilt，也可以导入任意本地 server.jar。<br>已有外部服务器目录（HMCL、手动搭建等）可以直接导入管理，不复制文件、不改动原有世界。</div>
          <div style="display:flex;gap:8px;justify-content:center;flex-wrap:wrap;">
            <button class="btn" id="srv-empty-new">新建服务器</button>
            <button class="btn secondary" id="srv-empty-import">导入已有服务器目录</button>
          </div>
        </div>`}
      </section>
    </div>`;

  const openCreate = () => openServerCreate();
  const newBtn = document.getElementById('srv-new');
  if (newBtn) newBtn.onclick = openCreate;
  const emptyNew = document.getElementById('srv-empty-new');
  if (emptyNew) emptyNew.onclick = openCreate;
  const importBtn = document.getElementById('srv-import');
  if (importBtn) importBtn.onclick = () => openServerImport();
  const emptyImport = document.getElementById('srv-empty-import');
  if (emptyImport) emptyImport.onclick = () => openServerImport();
  const refreshBtn = document.getElementById('srv-refresh');
  if (refreshBtn) refreshBtn.onclick = () => loadServers(state.serverSelected);
  view.querySelectorAll('[data-srv-id]').forEach((el) => {
    el.onclick = () => {
      state.serverSelected = el.dataset.srvId;
      state.serverTab = 'console';
      state.serverWasReady = false;
      state.serverLog = [];
      state.serverLogPaused = false;
      state.serverCmdHistory = [];
      state.serverCmdIndex = -1;
      state.serverPropsLoaded = false;
      state.serverFilesLoaded = { mods: false, plugins: false };
      state.serverBackupsLoaded = false;
      state.serverPlayersLoaded = false;
      state.serverAi = null;
      resetServerMusicState();
      const s = serverById(state.serverSelected);
      state.serverStatus = s ? s.status : null;
      render();
      startServerPolling();
    };
  });
  if (current) bindServerDetail(current);
}

function serverDetailHtml(s) {
  const status = state.serverStatus || s.status || {};
  return `
    <div class="server-detail">
      <div class="server-detail-head">
        <div>
          <div class="server-title">${esc(s.name)}${s.external_dir ? ' <span class="badge-ext">外部目录</span>' : ''}</div>
          <div class="muted server-subtitle">Minecraft ${esc(s.mc_version)} · ${esc(serverLoaderLabel(s.loader))}${s.loader_version ? ' ' + esc(s.loader_version) : ''} · 端口 ${esc(s.port)}${s.external_dir ? ' · 原地管理' : ''}</div>
          <div class="server-status-line"><span id="srv-status-dot" class="server-dot ${status.running ? (status.ready ? 'online' : 'starting') : 'stopped'}"></span><span id="srv-status-text">${serverStatusText(status)}</span><span class="muted" id="srv-players">${(status.players || []).length ? `在线玩家 ${status.players.length}：${esc(status.players.join('、'))}` : '在线玩家 0'}</span></div>
        </div>
        <div class="server-actions">
          <button class="btn" id="srv-start" ${status.running ? 'disabled' : ''}>${status.running ? (status.ready ? '运行中' : '启动中…') : '启动服务器'}</button>
          <button class="btn secondary" id="srv-stop" ${status.running ? '' : 'disabled'}>停止</button>
          <button class="btn secondary" id="srv-kill" ${status.running ? '' : 'disabled'}>强制结束</button>
          <button class="btn secondary" id="srv-settings">运行设置</button>
          <button class="btn secondary" id="srv-open">打开目录</button>
          <button class="btn danger" id="srv-delete">${s.external_dir ? '移出' : '删除'}</button>
        </div>
      </div>
      <div class="server-tabs" id="server-tabs">
        <button class="server-tab ${state.serverTab === 'console' ? 'active' : ''}" data-srv-tab="console">控制台</button>
        <button class="server-tab ${state.serverTab === 'ai' ? 'active' : ''}" data-srv-tab="ai">AI 修复</button>
        <button class="server-tab ${state.serverTab === 'config' ? 'active' : ''}" data-srv-tab="config">服务器设置</button>
        <button class="server-tab ${state.serverTab === 'mods' ? 'active' : ''}" data-srv-tab="mods">模组</button>
        <button class="server-tab ${state.serverTab === 'plugins' ? 'active' : ''}" data-srv-tab="plugins">插件</button>
        <button class="server-tab ${state.serverTab === 'players' ? 'active' : ''}" data-srv-tab="players">玩家</button>
        <button class="server-tab ${state.serverTab === 'backups' ? 'active' : ''}" data-srv-tab="backups">备份</button>
        <button class="server-tab ${state.serverTab === 'lan' ? 'active' : ''}" data-srv-tab="lan">联机</button>
        <button class="server-tab ${state.serverTab === 'music' ? 'active' : ''}" data-srv-tab="music">全服音乐</button>
      </div>
      <div id="server-tab-body" class="server-tab-body"></div>
    </div>`;
}

function bindServerDetail(s) {
  const start = document.getElementById('srv-start');
  if (start) start.onclick = () => startServer(s);
  const stop = document.getElementById('srv-stop');
  if (stop) stop.onclick = () => stopServer(s, false);
  const kill = document.getElementById('srv-kill');
  if (kill) kill.onclick = () => stopServer(s, true);
  const settings = document.getElementById('srv-settings');
  if (settings) settings.onclick = () => openServerSettings(s);
  const open = document.getElementById('srv-open');
  if (open) open.onclick = () => call('open_server_folder', { id: s.id }).catch(() => {});
  const del = document.getElementById('srv-delete');
  if (del) del.onclick = () => deleteServer(s);
  const switchTab = (tab) => {
    if (!tab) return;
    state.serverTab = tab;
    document.querySelectorAll('[data-srv-tab]').forEach((b) => b.classList.toggle('active', b.dataset.srvTab === tab));
    renderServerTab();
  };
  document.querySelectorAll('[data-srv-tab]').forEach((btn) => {
    btn.onclick = (event) => { event.preventDefault(); switchTab(btn.dataset.srvTab); };
  });
  const tabs = document.getElementById('server-tabs');
  if (tabs) {
    tabs.onclick = (event) => {
      const btn = event.target.closest('[data-srv-tab]');
      if (btn) switchTab(btn.dataset.srvTab);
    };
  }
  renderServerTab();
}

async function startServer(s) {
  if (!s.eula) {
    toast('请先在“服务器设置”里同意 Minecraft EULA', 6000);
    return;
  }
  const btn = document.getElementById('srv-start');
  if (btn) { btn.disabled = true; btn.textContent = '启动中…'; }
  try {
    const status = await call('start_server', { id: s.id });
    state.serverStatus = status;
    if (s) s.status = status;
    state.serverWasReady = !!(status && status.ready);
    await loadServerConsole(s.id);
    updateServerStatusUi();
    paintServerConsole();
    toast('服务器已启动，正在等待就绪…', 4000);
    startServerPolling();
  } catch (_) {
    await refreshServerStatus();
  }
}

async function stopServer(s, force) {
  const ok = await askConfirm(
    force ? '强制结束服务器？' : '停止服务器？',
    force ? '强制结束会直接杀掉进程，世界可能来不及完整保存。建议优先使用“停止”。' : '启动器会先向服务器发送 stop，让世界正常保存；10 秒内没有退出才会强制结束。',
    force ? '强制结束' : '停止服务器',
  );
  if (!ok) return;
  try {
    await call(force ? 'kill_server' : 'stop_server', { id: s.id });
    toast(force ? '已强制结束服务器' : '服务器已停止', 3000);
    await refreshServerStatus();
  } catch (_) { /* call 已提示 */ }
}

async function deleteServer(s) {
  const external = !!s.external_dir;
  const ok = external
    ? await askConfirm('移出外部服务器？', `将只从启动器列表移除「${s.name}」的管理记录，不会修改或删除外部目录 ${s.external_dir} 里的任何文件，之后可以随时重新导入。`, '移出')
    : await askConfirm('删除服务器？', `将删除「${s.name}」的整个服务器目录，包括世界、模组和配置，无法恢复。`, '删除');
  if (!ok) return;
  try {
    await call('delete_server', { id: s.id });
    toast(external ? '已移出列表，外部目录未删除' : '服务器已删除', 3000);
    state.serverSelected = '';
    await loadServers();
  } catch (_) { /* call 已提示 */ }
}

async function renderServerTab() {
  const body = document.getElementById('server-tab-body');
  const s = serverById(state.serverSelected);
  if (!body || !s) return;
  if (state.serverTab !== 'music') stopServerMusicTimer();
  if (state.serverTab === 'music') {
    if (state.serverMusicServerId !== s.id || !state.serverMusic) {
      if (state.serverMusicServerId !== s.id) resetServerMusicState();
      state.serverMusicServerId = s.id;
      state.serverMusicLoading = true;
      body.innerHTML = '<div class="loading-text">正在读取全服音乐…</div><div class="loading-bar"></div>';
      try {
        const st = await call('server_music_state', { id: s.id });
        if (state.serverSelected !== s.id) return;
        setServerMusicState(s.id, st);
      } catch (err) {
        state.serverMusicLoading = false;
        if (state.serverSelected === s.id && state.serverTab === 'music') {
          state.serverMusicServerId = '';
          const msg = typeof err === 'string' ? err : (err && err.message) || '未知错误';
          body.innerHTML = `<div class="music-empty">读取全服音乐失败：${esc(msg)}<br><button class="btn secondary" id="srvmusic-retry" type="button" style="width:auto;margin-top:8px;padding:6px 14px;">重试</button></div>`;
          const retry = document.getElementById('srvmusic-retry');
          if (retry) retry.onclick = () => renderServerTab();
        }
        return;
      } finally {
        state.serverMusicLoading = false;
      }
      if (state.serverSelected !== s.id || state.serverTab !== 'music') return;
    }
    renderServerMusic(body, s);
    const sm = state.serverMusicSearch;
    if (!sm.searched && !sm.loading && !sm.error) {
      const sid = s.id;
      setTimeout(() => {
        if (state.view === 'server' && state.serverSelected === sid && state.serverTab === 'music'
          && !sm.searched && !sm.loading && !sm.error) {
          searchServerMusic({ initial: true });
        }
      }, 0);
    }
    return;
  }
  if (state.serverTab === 'console') {
    body.innerHTML = `
      <div class="server-console-head">
        <span>服务器控制台</span>
        <div class="server-console-actions">
          <button class="btn secondary server-mini-btn" id="srv-log-pause">${state.serverLogPaused ? '继续滚动' : '暂停滚动'}</button>
          <button class="btn secondary server-mini-btn" id="srv-log-clear">清空显示</button>
        </div>
      </div>
      <pre class="server-console" id="server-console"></pre>
      <div class="server-command-row">
        <input id="srv-command" class="server-command-input" placeholder="输入服务器命令，例如 list、say 你好、op 玩家名（↑↓ 翻历史）" autocomplete="off">
        <button class="btn" id="srv-send">发送</button>
      </div>`;
    paintServerConsole(true);
    const input = document.getElementById('srv-command');
    const send = () => sendServerCommand(input);
    const sendBtn = document.getElementById('srv-send');
    if (sendBtn) sendBtn.onclick = send;
    if (input) {
      input.onkeydown = (e) => {
        if (e.key === 'Enter') { send(); return; }
        if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
        if (!state.serverCmdHistory.length) return;
        e.preventDefault();
        if (e.key === 'ArrowUp') {
          state.serverCmdIndex = state.serverCmdIndex < 0
            ? state.serverCmdHistory.length - 1
            : Math.max(0, state.serverCmdIndex - 1);
        } else {
          state.serverCmdIndex = Math.min(state.serverCmdHistory.length - 1, state.serverCmdIndex + 1);
          if (state.serverCmdIndex >= state.serverCmdHistory.length - 1) state.serverCmdIndex = -1;
        }
        input.value = state.serverCmdIndex >= 0 ? state.serverCmdHistory[state.serverCmdIndex] : '';
        const end = input.value.length;
        setTimeout(() => input.setSelectionRange(end, end), 0);
      };
    }
    const pause = document.getElementById('srv-log-pause');
    if (pause) pause.onclick = () => {
      state.serverLogPaused = !state.serverLogPaused;
      pause.textContent = state.serverLogPaused ? '继续滚动' : '暂停滚动';
      if (!state.serverLogPaused) paintServerConsole(true);
    };
    const clear = document.getElementById('srv-log-clear');
    if (clear) clear.onclick = async () => {
      try {
        await call('clear_server_log', { id: s.id });
        state.serverLog = [];
        paintServerConsole(true, true);
      } catch (_) { /* call 已提示 */ }
    };
    return;
  }
  if (state.serverTab === 'ai') {
    renderServerAi(body, s);
    return;
  }
  if (state.serverTab === 'lan') {
    body.innerHTML = serverLanHtml(s);
    bindServerLanTab(s);
    return;
  }
  if (state.serverTab === 'players') {
    if (!state.serverPlayersLoaded) {
      body.innerHTML = '<div class="loading-text">正在读取玩家名单…</div><div class="loading-bar"></div>';
      try {
        state.serverPlayers = await call('get_server_players', { id: s.id });
        state.serverPlayersLoaded = true;
      } catch (_) {
        state.serverPlayers = null;
      }
      return renderServerTab();
    }
    renderServerPlayers(body, s);
    return;
  }
  if (state.serverTab === 'backups') {
    if (!state.serverBackupsLoaded) {
      body.innerHTML = '<div class="loading-text">正在读取备份列表…</div><div class="loading-bar"></div>';
      try {
        state.serverBackups = await call('list_server_backups', { id: s.id });
        state.serverBackupsLoaded = true;
      } catch (_) {
        state.serverBackups = [];
      }
      return renderServerTab();
    }
    renderServerBackups(body, s);
    return;
  }
  if (state.serverTab === 'config') {
    if (!state.serverPropsLoaded) {
      body.innerHTML = '<div class="loading-text">正在读取 server.properties…</div><div class="loading-bar"></div>';
      try {
        state.serverProps = await call('get_server_properties', { id: s.id });
        state.serverPropsLoaded = true;
      } catch (_) {
        state.serverProps = [];
      }
      return renderServerTab();
    }
    renderServerConfig(body, s);
    return;
  }
  const folder = state.serverTab;
  if (!state.serverFilesLoaded[folder]) {
    body.innerHTML = '<div class="loading-text">正在读取文件…</div><div class="loading-bar"></div>';
    try {
      state.serverFiles[folder] = await call('list_server_files', { id: s.id, folder });
      state.serverFilesLoaded[folder] = true;
    } catch (_) {
      state.serverFiles[folder] = [];
    }
    return renderServerTab();
  }
  renderServerFiles(body, s, folder);
}

/* ---------------- 服务器全服音乐 ---------------- */
// 原理：Minecraft 原版协议不能直接推任意音频，所以启动器把歌单转成 Ogg，
// 打包成服务器资源包并通过内置 HTTP 服务提供给客户端，再用原版 /playsound
// 命令让所有在线玩家同时听到。歌单或资源包设置改动后，运行中的服务器需要重启一次。
let serverMusicTimer = null;

function stopServerMusicTimer() {
  if (serverMusicTimer) {
    clearInterval(serverMusicTimer);
    serverMusicTimer = null;
  }
}

function defaultServerMusicSearch() {
  const platform = state.music && ['netease', 'kuwo', 'kugou'].includes(state.music.platform)
    ? state.music.platform : 'netease';
  return {
    platform,
    query: MUSIC_HOT_QUERY,
    results: [],
    searched: false,
    loading: false,
    error: '',
    notice: '',
    seq: 0,
    adding: {},
  };
}

function resetServerMusicState() {
  stopServerMusicTimer();
  state.serverMusic = null;
  state.serverMusicServerId = '';
  state.serverMusicLoading = false;
  state.serverMusicBusy = false;
  state.serverMusicBusyKind = '';
  state.serverMusicBusyLabel = '';
  state.serverMusicSettingsOpen = false;
  state.serverMusicLastTrackId = '';
  state.serverMusicBaseAt = 0;
  state.serverMusicSearch = defaultServerMusicSearch();
}

function serverMusicPlatformName(id) {
  return (MUSIC_PLATFORMS.find((p) => p.id === id) || {}).name || id || '在线音乐';
}

function serverMusicFmtBytes(n) {
  const value = Number(n) || 0;
  if (value >= 1048576) return `${(value / 1048576).toFixed(1)} MB`;
  if (value >= 1024) return `${Math.round(value / 1024)} KB`;
  return `${value} B`;
}

function setServerMusicState(id, st) {
  if (!id || !st) return;
  if (state.serverMusicServerId !== id && state.serverSelected !== id) return;
  state.serverMusicServerId = id;
  state.serverMusic = st;
  state.serverMusicBaseAt = Date.now();
  const pid = st.playback && st.playback.trackId;
  if (pid) state.serverMusicLastTrackId = pid;
}

function serverMusicCurrentElapsed() {
  const pb = state.serverMusic && state.serverMusic.playback;
  if (!pb) return 0;
  const base = Number(pb.elapsedMs) || 0;
  const since = state.serverMusicBaseAt ? Math.max(0, Date.now() - state.serverMusicBaseAt) : 0;
  const total = Number(pb.durationMs) || 0;
  const value = base + since;
  return total > 0 ? Math.min(total, value) : value;
}

function serverMusicLastPlayableId() {
  const sm = state.serverMusic;
  const id = state.serverMusicLastTrackId;
  if (!sm || !id) return null;
  return (sm.tracks || []).some((t) => t.id === id) ? id : null;
}

function refreshServerMusicState(id) {
  if (!id || state.serverMusicServerId !== id) return;
  invoke('server_music_state', { id }).then((st) => {
    if (state.serverSelected !== id) return;
    setServerMusicState(id, st);
    if (state.view === 'server' && state.serverTab === 'music' && !state.serverMusicBusy) renderServerTab();
  }).catch(() => {});
}

function startServerMusicTimer() {
  stopServerMusicTimer();
  const pb = state.serverMusic && state.serverMusic.playback;
  if (!pb || !pb.playing || !document.querySelector('[data-srvmusic-bar]')) return;
  serverMusicTimer = setInterval(() => {
    const bar = document.querySelector('[data-srvmusic-bar]');
    if (!bar) { stopServerMusicTimer(); return; }
    const curPb = state.serverMusic && state.serverMusic.playback;
    if (!curPb || !curPb.playing) return;
    const elapsed = serverMusicCurrentElapsed();
    const total = Number(curPb.durationMs) || 0;
    bar.style.width = `${total > 0 ? Math.min(100, (elapsed / total) * 100) : 0}%`;
    const label = document.querySelector('[data-srvmusic-elapsed]');
    if (label) label.textContent = musicFmtClock(elapsed / 1000);
  }, 1000);
}

function renderServerMusic(body, s) {
  const sm = state.serverMusic;
  if (!sm || state.serverMusicServerId !== s.id) return;
  stopServerMusicTimer();
  const tracks = Array.isArray(sm.tracks) ? sm.tracks : [];
  const config = sm.config || {};
  const pb = sm.playback && sm.playback.playing ? sm.playback : null;
  const busy = !!state.serverMusicBusy;
  const canPlay = !!sm.serverReady && !busy;
  const smSearch = state.serverMusicSearch || defaultServerMusicSearch();
  const cur = pb ? tracks.find((t) => t.id === pb.trackId) : null;

  let nowTitle = '全服歌单还是空的';
  let nowSub = '在右侧在线搜歌，或点击「添加本地音乐」把音频加入歌单。';
  if (tracks.length) {
    if (!sm.serverRunning) {
      nowTitle = '全服歌单已就绪';
      nowSub = '服务器当前未运行；启动服务器后点击播放，所有在线玩家都能听见。';
    } else if (!sm.serverReady) {
      nowTitle = '服务器正在启动';
      nowSub = '等待服务器就绪后即可播放全服音乐。';
    } else {
      nowTitle = '全服歌单已就绪';
      nowSub = '点击播放，所有在线玩家都会听见；支持上一首 / 下一首 / 自动连播。';
    }
  }
  if (cur) {
    const parts = [cur.artist || '未知歌手', cur.source === 'online' ? serverMusicPlatformName(cur.platform) : '本地音乐', '所有在线玩家可听见'];
    nowTitle = cur.title || '未知歌曲';
    nowSub = parts.join(' · ');
  }

  const elapsed = serverMusicCurrentElapsed();
  const durationMs = pb ? (Number(pb.durationMs) || 0) : 0;
  const pct = durationMs > 0 ? Math.min(100, (elapsed / durationMs) * 100) : 0;
  const packUrl = sm.packUrl || '';
  const autoBase = `http://${sm.lanIp || '<本机局域网IP>'}:${sm.hostPort || config.port || 25600}`;

  const alerts = [];
  if (!sm.ffmpeg) {
    alerts.push('<div class="srvmusic-alert warn"><span>未检测到 ffmpeg：添加本地或在线音乐时无法转换为 Minecraft 能播放的 Ogg 格式。请先安装 ffmpeg（Linux 可执行 <b>sudo apt install ffmpeg</b>，Windows 请把 ffmpeg.exe 放进 PATH）后重试。</span></div>');
  }
  if (sm.restartRequired) {
    alerts.push(`<div class="srvmusic-alert warn"><span>歌单或资源包设置已更新，正在运行的服务器还没加载新的音乐资源包，播放会被拒绝。</span><button class="btn" id="srvmusic-restart" type="button" ${busy ? 'disabled' : ''}>立即重启服务器</button></div>`);
  }
  if (tracks.length && !sm.serverRunning) {
    alerts.push('<div class="srvmusic-alert info"><span>服务器当前未运行。启动服务器时，启动器会自动把歌单打包为资源包并写入服务器配置，开服后即可播放。</span></div>');
  }

  const trackRows = tracks.map((track, i) => {
    const active = !!(pb && pb.trackId === track.id);
    const sourceLabel = track.source === 'online' ? serverMusicPlatformName(track.platform) : '本地音乐';
    const sub = [track.artist || '未知歌手', sourceLabel].join(' · ');
    return `<div class="srvmusic-track ${active ? 'active' : ''}">
      <div class="srvmusic-track-idx">${active ? '<span class="music-eq"><i></i><i></i><i></i></span>' : (i + 1)}</div>
      <div class="srvmusic-track-main">
        <div class="music-track-title" title="${esc(track.title || '')}">${esc(track.title || '未知歌曲')}</div>
        <div class="music-track-sub" title="${esc(sub)}">${esc(sub)}</div>
      </div>
      <div class="srvmusic-track-side">
        <span class="music-badge dim-badge">${esc(sourceLabel)}</span>
        <span class="music-track-dur">${musicFmtTrackDuration(track.durationMs)}</span>
        <button class="btn btn-sm music-online-play" type="button" data-srvmusic-track-play="${esc(track.id)}" ${canPlay && !active ? '' : 'disabled'}>${active ? '播放中' : '播放'}</button>
        <button class="btn btn-sm secondary" type="button" data-srvmusic-track-remove="${esc(track.id)}" ${busy ? 'disabled' : ''}>移除</button>
      </div>
    </div>`;
  }).join('');

  const playlistBody = tracks.length
    ? `<div class="srvmusic-list" id="srvmusic-list">${trackRows}</div>`
    : '<div class="music-empty">全服歌单还是空的。<br>点击上方「添加本地音乐」把电脑里的音频转换后加入，或在右侧搜索在线歌曲加入。</div>';

  const addLocalLabel = busy && state.serverMusicBusyKind === 'add-local'
    ? esc(state.serverMusicBusyLabel || '正在转换…')
    : '+ 添加本地音乐';

  // 局部重绘（切歌、开关设置、加入歌曲）时保留页面与列表滚动位置，
  // 避免用户每次点一下就被弹回顶部。
  const prevBodyScroll = body.scrollTop;
  const prevList = document.getElementById('srvmusic-list');
  const prevListScroll = prevList ? prevList.scrollTop : 0;
  const prevResults = document.getElementById('srvmusic-results');
  const prevResultsScroll = prevResults ? prevResults.scrollTop : 0;

  const settingsOpen = state.serverMusicSettingsOpen ? 'open' : '';
  const settingsHtml = `<details class="srvmusic-settings" ${settingsOpen}>
    <summary>全服音乐设置</summary>
    <div class="srvmusic-settings-body">
      <label class="srvmusic-check">
        <input type="checkbox" id="srvmusic-require-pack" ${config.requirePack ? 'checked' : ''} ${busy ? 'disabled' : ''}>
        <span><b>强制玩家加载音乐资源包</b><small>开启后，没下载资源包的玩家会被拦在服务器外，确保每个进服的玩家都能听见音乐；关闭后不下载资源包的玩家会听不到声音。</small></span>
      </label>
      <label class="srvmusic-check">
        <input type="checkbox" id="srvmusic-auto-next" ${config.autoNext ? 'checked' : ''} ${busy ? 'disabled' : ''}>
        <span><b>自动连播</b><small>一首歌播完后自动播放歌单里的下一首；关闭后播完当前歌曲就停止。</small></span>
      </label>
      <div>
        <label class="srvmusic-field-label" for="srvmusic-public-base">玩家下载资源包的地址（对外访问地址）</label>
        <div class="srvmusic-url-row">
          <input id="srvmusic-public-base" type="text" value="${esc(config.publicBase || '')}" placeholder="留空自动使用 ${esc(autoBase)}" autocomplete="off" spellcheck="false">
          <button class="btn secondary" id="srvmusic-save-base" type="button" ${busy ? 'disabled' : ''}>保存</button>
        </div>
        <div class="srvmusic-hint">当前资源包地址：${packUrl ? `<span class="srvmusic-url">${esc(packUrl)}</span>` : '歌单为空，添加歌曲后自动生成。'}<br>玩家网络必须能访问这个地址才能下载资源包并听到音乐。同一局域网开服留空即可；外网开服请填写公网 IP 或域名，并把启动器用的端口做端口转发。</div>
      </div>
    </div>
  </details>`;

  body.innerHTML = `<div class="srvmusic">
    ${alerts.join('')}
    <div class="srvmusic-player">
      <div class="srvmusic-now">
        <div class="srvmusic-kicker">${pb ? '<span class="music-eq"><i></i><i></i><i></i></span> 正在全服播放' : '全服音乐'}</div>
        <div class="srvmusic-now-title" title="${esc(nowTitle)}">${esc(nowTitle)}</div>
        <div class="srvmusic-now-sub">${esc(nowSub)}</div>
        <div class="srvmusic-progress"><div class="srvmusic-progress-bar" data-srvmusic-bar style="width:${pct.toFixed(1)}%"></div></div>
        <div class="srvmusic-time"><span data-srvmusic-elapsed>${musicFmtClock(elapsed / 1000)}</span><span>/</span><span>${pb ? musicFmtClock(durationMs / 1000) : '00:00'}</span></div>
      </div>
      <div class="srvmusic-controls">
        <button class="btn secondary" id="srvmusic-prev" type="button" ${canPlay && tracks.length ? '' : 'disabled'}>上一首</button>
        <button class="btn primary-play" id="srvmusic-play" type="button" ${canPlay && tracks.length && !pb ? '' : 'disabled'}>${pb ? '播放中' : '播放全服音乐'}</button>
        <button class="btn secondary" id="srvmusic-stop" type="button" ${pb && !busy ? '' : 'disabled'}>停止</button>
        <button class="btn secondary" id="srvmusic-next" type="button" ${canPlay && tracks.length ? '' : 'disabled'}>下一首</button>
      </div>
    </div>
    <div class="srvmusic-grid">
      <section class="srvmusic-col">
        <div class="srvmusic-col-head">
          <h4>全服歌单 <span class="srvmusic-count">${tracks.length} 首</span></h4>
          <button class="btn secondary" id="srvmusic-add-local" type="button" ${busy || !sm.ffmpeg ? 'disabled' : ''}>${addLocalLabel}</button>
        </div>
        <div class="srvmusic-col-sub">${tracks.length
          ? `玩家进服时会自动下载音乐资源包（${serverMusicFmtBytes(sm.packBytes)}），下载完成后播放全服音乐。`
          : '支持 mp3 / flac / wav / ogg / m4a / aac / opus 等格式，加入时会自动转换为 Minecraft 可播放的 Ogg。'}</div>
        ${playlistBody}
      </section>
      <section class="srvmusic-col">
        <div class="srvmusic-col-head">
          <h4>在线搜歌</h4>
        </div>
        <div class="srvmusic-search-row">
          <select id="srvmusic-platform" class="music-platform-select" title="选择搜索平台">
            ${MUSIC_PLATFORMS.map((p) => `<option value="${p.id}" ${smSearch.platform === p.id ? 'selected' : ''}>${p.name}</option>`).join('')}
          </select>
          <input id="srvmusic-query" class="music-search" type="search" placeholder="输入歌名、歌手或专辑…" value="${esc(smSearch.query || '')}" autocomplete="off">
          <button class="btn music-online-go" id="srvmusic-search-go" type="button">搜索</button>
        </div>
        <div id="srvmusic-results" class="srvmusic-results"></div>
        <div class="srvmusic-hint">点「加入歌单」后，启动器会下载歌曲并转换成 Ogg 加入全服歌单。网易云风控时会自动回退到酷我 / 酷狗。</div>
      </section>
    </div>
    ${settingsHtml}
  </div>`;

  bindServerMusic(s, body);
  body.scrollTop = prevBodyScroll;
  const nextList = document.getElementById('srvmusic-list');
  if (nextList) nextList.scrollTop = prevListScroll;
  const nextResults = document.getElementById('srvmusic-results');
  if (nextResults) nextResults.scrollTop = prevResultsScroll;
  startServerMusicTimer();
}

function paintServerMusicResults() {
  const sm = state.serverMusicSearch;
  const go = document.getElementById('srvmusic-search-go');
  if (go) {
    go.disabled = !!sm.loading;
    go.textContent = sm.loading ? '搜索中…' : '搜索';
  }
  const box = document.getElementById('srvmusic-results');
  if (!box) return;
  const scrollTop = box.scrollTop;
  if (sm.loading && !sm.results.length) {
    box.innerHTML = '<div class="music-empty">正在搜索，请稍候…</div>';
    return;
  }
  if (sm.error) {
    box.innerHTML = `<div class="music-empty">搜索失败：${esc(sm.error)}<br>请检查网络后重试，或换一个平台。</div>`;
    return;
  }
  if (!sm.searched) {
    box.innerHTML = '<div class="music-empty">正在加载当前平台的热门歌曲，也可以输入歌名 / 歌手 / 专辑搜索。</div>';
    return;
  }
  if (!sm.results.length) {
    box.innerHTML = `<div class="music-empty">没有搜索到「${esc(String(sm.query || '').trim())}」<br>换个关键词、歌手名，或者换一个平台试试。</div>`;
    return;
  }
  const notice = sm.notice ? `<div class="music-online-notice">${esc(sm.notice)}</div>` : '';
  box.innerHTML = notice + sm.results.map((song, i) => {
    const key = `${song.platform}:${song.id}`;
    const adding = !!sm.adding[key];
    const sub = [song.artist, song.album].filter(Boolean).join(' · ') || '—';
    return `<div class="srvmusic-result">
      <div class="music-online-cover">${song.cover ? `<img src="${esc(song.cover)}" alt="" loading="lazy" />` : musicCoverNoteHtml()}</div>
      <div class="srvmusic-result-info">
        <div class="music-track-title" title="${esc(song.title || '')}">${esc(song.title || '未知歌曲')}</div>
        <div class="music-track-sub" title="${esc(sub)}">${esc(sub)}</div>
      </div>
      <div class="srvmusic-result-side">
        <span class="music-badge dim-badge">${esc(serverMusicPlatformName(song.platform))}</span>
        <span class="music-track-dur">${musicFmtTrackDuration(song.durationMs)}</span>
        <button class="btn btn-sm music-online-play srvmusic-add-online" type="button" data-srvmusic-add-online="${i}" ${adding ? 'disabled' : ''}>${adding ? '加入中…' : '加入歌单'}</button>
      </div>
    </div>`;
  }).join('');
  box.querySelectorAll('[data-srvmusic-add-online]').forEach((btn) => {
    btn.onclick = () => {
      const song = sm.results[Number(btn.dataset.srvmusicAddOnline)];
      if (song) addOnlineSongToServerMusic(song);
    };
  });
  box.querySelectorAll('.music-online-cover img').forEach((img) => {
    img.onerror = () => {
      const parent = img.parentElement;
      if (parent) parent.innerHTML = musicCoverNoteHtml();
    };
  });
  box.scrollTop = scrollTop;
}

function bindServerMusic(s, body) {
  const serverId = s.id;
  const sm = state.serverMusicSearch;
  const addBtn = document.getElementById('srvmusic-add-local');
  if (addBtn) addBtn.onclick = () => pickServerMusicFiles();
  const restartBtn = document.getElementById('srvmusic-restart');
  if (restartBtn) restartBtn.onclick = () => restartServerForMusic(s);
  const prevBtn = document.getElementById('srvmusic-prev');
  if (prevBtn) prevBtn.onclick = () => runServerMusicAction('server_music_prev', { id: serverId }, '', '正在切换…');
  const nextBtn = document.getElementById('srvmusic-next');
  if (nextBtn) nextBtn.onclick = () => runServerMusicAction('server_music_next', { id: serverId }, '', '正在切换…');
  const playBtn = document.getElementById('srvmusic-play');
  if (playBtn) playBtn.onclick = () => playServerMusicTrack(serverMusicLastPlayableId());
  const stopBtn = document.getElementById('srvmusic-stop');
  if (stopBtn) stopBtn.onclick = () => runServerMusicAction('server_music_stop', { id: serverId }, '已停止全服播放', '正在停止…');
  body.querySelectorAll('[data-srvmusic-track-play]').forEach((btn) => {
    btn.onclick = () => playServerMusicTrack(btn.dataset.srvmusicTrackPlay);
  });
  body.querySelectorAll('[data-srvmusic-track-remove]').forEach((btn) => {
    btn.onclick = () => removeServerMusicTrack(btn.dataset.srvmusicTrackRemove);
  });

  const sel = document.getElementById('srvmusic-platform');
  if (sel) {
    sel.onchange = () => {
      sm.platform = sel.value;
      const q = String(sm.query || '').trim();
      if (!q || q === MUSIC_HOT_QUERY) {
        sm.query = MUSIC_HOT_QUERY;
        const input = document.getElementById('srvmusic-query');
        if (input) input.value = MUSIC_HOT_QUERY;
      }
      searchServerMusic({ force: true });
    };
  }
  const queryInput = document.getElementById('srvmusic-query');
  if (queryInput) {
    queryInput.oninput = () => {
      sm.query = queryInput.value;
      if (!sm.query.trim() && (sm.searched || sm.error || sm.loading)) {
        sm.seq += 1;
        sm.loading = false;
        sm.searched = false;
        sm.error = '';
        sm.notice = '';
        sm.results = [];
        paintServerMusicResults();
      }
    };
    queryInput.onkeydown = (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        sm.query = queryInput.value;
        searchServerMusic({ force: true });
      }
    };
  }
  const goBtn = document.getElementById('srvmusic-search-go');
  if (goBtn) {
    goBtn.onclick = () => {
      if (queryInput) sm.query = queryInput.value;
      searchServerMusic({ force: true });
    };
  }

  const details = body.querySelector('details.srvmusic-settings');
  if (details) {
    details.addEventListener('toggle', () => { state.serverMusicSettingsOpen = details.open; });
  }
  const reqPack = document.getElementById('srvmusic-require-pack');
  if (reqPack) {
    reqPack.onchange = () => patchServerMusicConfig(
      { requirePack: reqPack.checked },
      reqPack.checked ? '已开启强制资源包' : '已关闭强制资源包（未下载资源包的玩家将听不到音乐）',
    );
  }
  const autoNext = document.getElementById('srvmusic-auto-next');
  if (autoNext) {
    autoNext.onchange = () => patchServerMusicConfig(
      { autoNext: autoNext.checked },
      autoNext.checked ? '已开启自动连播' : '已关闭自动连播',
    );
  }
  const saveBase = document.getElementById('srvmusic-save-base');
  if (saveBase) {
    saveBase.onclick = () => {
      const input = document.getElementById('srvmusic-public-base');
      const value = input ? input.value.trim() : '';
      patchServerMusicConfig(
        { publicBase: value },
        value ? '已保存对外访问地址' : '已恢复自动使用局域网地址',
      );
    };
  }
  paintServerMusicResults();
}

async function searchServerMusic(options = {}) {
  const sm = state.serverMusicSearch;
  const serverId = state.serverSelected;
  if (!serverId) return;
  const query = String(sm.query || '').trim() || MUSIC_HOT_QUERY;
  sm.query = query;
  const queryBox = document.getElementById('srvmusic-query');
  if (queryBox && !queryBox.value.trim()) queryBox.value = query;
  if (sm.loading && !options.force) return;
  const seq = ++sm.seq;
  sm.loading = true;
  sm.searched = true;
  sm.error = '';
  sm.notice = '';
  sm.results = [];
  paintServerMusicResults();
  try {
    const results = await call('music_search_online', { platform: sm.platform, query });
    if (seq !== sm.seq || state.serverMusicSearch !== sm || state.serverSelected !== serverId) return;
    sm.results = Array.isArray(results) ? results : [];
    if (sm.platform === 'netease' && sm.results.length
      && sm.results.every((song) => song && song.platform && song.platform !== 'netease')) {
      const fb = sm.results[0].platform;
      const fbName = fb === 'kugou' ? '酷狗音乐' : (fb === 'kuwo' ? '酷我音乐' : fb);
      sm.notice = `网易云音乐触发风控，已自动切换为${fbName}的搜索结果（可稍后再切回网易云重试）。`;
    }
  } catch (err) {
    if (seq !== sm.seq || state.serverMusicSearch !== sm) return;
    sm.results = [];
    sm.error = typeof err === 'string' ? err : (err && err.message) || '搜索失败';
  } finally {
    if (seq === sm.seq && state.serverMusicSearch === sm) {
      sm.loading = false;
      paintServerMusicResults();
    }
  }
}

async function pickServerMusicFiles() {
  if (state.serverMusicBusy) return;
  let paths = [];
  try {
    const picked = await invoke('plugin:dialog|open', {
      options: {
        multiple: true,
        directory: false,
        title: '选择要加入全服歌单的音乐',
        filters: [{ name: '音频文件', extensions: ['mp3', 'flac', 'wav', 'ogg', 'm4a', 'aac', 'opus', 'wma', 'aiff'] }],
      },
    });
    paths = normalizeDialogPaths(picked);
  } catch (_) {
    const manual = window.prompt('无法打开文件选择器，请填写音频文件绝对路径（多个用换行分隔）：');
    paths = manual ? manual.split(/\r?\n/).map((p) => p.trim()).filter(Boolean) : [];
  }
  if (!paths.length) return;
  await addLocalServerMusicFiles(paths);
}

async function addLocalServerMusicFiles(paths) {
  const serverId = state.serverSelected;
  if (!serverId || state.serverMusicBusy) return;
  state.serverMusicBusy = true;
  state.serverMusicBusyKind = 'add-local';
  state.serverMusicBusyLabel = '正在转换音频…';
  if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
  try {
    const res = await call('server_music_add_local', { id: serverId, paths });
    if (state.serverSelected === serverId) {
      if (res && res.state) setServerMusicState(serverId, res.state);
      const added = Number(res && res.added) || 0;
      const failed = Array.isArray(res && res.failed) ? res.failed : [];
      if (added > 0) {
        let msg = `已添加 ${added} 首到全服歌单`;
        if (failed.length) msg += `，${failed.length} 首失败`;
        if (state.serverMusic && state.serverMusic.restartRequired) msg += '；重启服务器后生效';
        toast(msg, 5200);
        if (failed.length) {
          toast(`未添加：${failed.slice(0, 3).join('；')}${failed.length > 3 ? ' 等' : ''}`, 9000);
        }
      } else if (failed.length) {
        toast(`添加失败：${failed.slice(0, 3).join('；')}${failed.length > 3 ? ' 等' : ''}`, 9000);
      }
    }
  } catch (_) { /* call 已提示 */ }
  finally {
    if (state.serverSelected === serverId) {
      state.serverMusicBusy = false;
      state.serverMusicBusyKind = '';
      state.serverMusicBusyLabel = '';
      if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
    }
  }
}

async function addOnlineSongToServerMusic(song) {
  const serverId = state.serverSelected;
  const sm = state.serverMusicSearch;
  if (!serverId || !song || !song.id) return;
  const key = `${song.platform}:${song.id}`;
  if (sm.adding[key]) return;
  sm.adding[key] = true;
  paintServerMusicResults();
  try {
    const next = await call('server_music_add_online', {
      id: serverId,
      platform: song.platform,
      songId: String(song.id),
      title: String(song.title || ''),
      artist: String(song.artist || ''),
      durationMs: Number(song.durationMs) || 0,
    });
    if (state.serverSelected === serverId && state.serverMusicSearch === sm) {
      setServerMusicState(serverId, next);
      toast(`已加入全服歌单：${song.title || '歌曲'}${next && next.restartRequired ? '（重启服务器后生效）' : ''}`, 4200);
    }
  } catch (_) { /* call 已提示 */ }
  finally {
    delete sm.adding[key];
    if (state.serverSelected === serverId && state.view === 'server' && state.serverTab === 'music'
      && state.serverMusicSearch === sm && !state.serverMusicBusy) {
      renderServerTab();
    } else if (state.serverMusicSearch === sm) {
      paintServerMusicResults();
    }
  }
}

async function runServerMusicAction(cmd, args, okMsg, busyLabel) {
  const serverId = state.serverSelected;
  if (!serverId || state.serverMusicBusy) return;
  state.serverMusicBusy = true;
  state.serverMusicBusyKind = 'action';
  state.serverMusicBusyLabel = busyLabel || '处理中…';
  if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
  try {
    const st = await call(cmd, args);
    if (state.serverSelected === serverId && st) setServerMusicState(serverId, st);
    if (okMsg) toast(okMsg, 2600);
  } catch (_) { /* call 已提示 */ }
  finally {
    if (state.serverSelected === serverId) {
      state.serverMusicBusy = false;
      state.serverMusicBusyKind = '';
      state.serverMusicBusyLabel = '';
      if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
    }
  }
}

async function playServerMusicTrack(trackId) {
  const serverId = state.serverSelected;
  if (!serverId || state.serverMusicBusy) return;
  state.serverMusicBusy = true;
  state.serverMusicBusyKind = 'action';
  state.serverMusicBusyLabel = '正在播放…';
  if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
  try {
    const st = await call('server_music_play', { id: serverId, trackId: trackId || null });
    if (state.serverSelected === serverId && st) setServerMusicState(serverId, st);
  } catch (_) { /* call 已提示 */ }
  finally {
    if (state.serverSelected === serverId) {
      state.serverMusicBusy = false;
      state.serverMusicBusyKind = '';
      state.serverMusicBusyLabel = '';
      if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
    }
  }
}

async function removeServerMusicTrack(trackId) {
  const serverId = state.serverSelected;
  const sm = state.serverMusic;
  const track = sm && (sm.tracks || []).find((t) => t.id === trackId);
  if (!serverId || !track || state.serverMusicBusy) return;
  const ok = await askConfirm(
    '从全服歌单移除？',
    `将从全服歌单移除「${track.title || '这首歌'}」，正在播放时会立刻停止，所有玩家都听不到这首歌了。`,
    '移除',
  );
  if (!ok || state.serverSelected !== serverId) return;
  await runServerMusicAction('server_music_remove', { id: serverId, trackId }, `已移除：${track.title || '歌曲'}`, '正在移除…');
}

async function patchServerMusicConfig(patch, okMsg) {
  const serverId = state.serverSelected;
  if (!serverId || state.serverMusicBusy) return;
  state.serverMusicBusy = true;
  state.serverMusicBusyKind = 'config';
  state.serverMusicBusyLabel = '保存中…';
  if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
  try {
    const st = await call('server_music_update_config', { id: serverId, ...patch });
    if (state.serverSelected === serverId && st) setServerMusicState(serverId, st);
    if (okMsg) toast(okMsg, 2800);
  } catch (_) { /* call 已提示 */ }
  finally {
    if (state.serverSelected === serverId) {
      state.serverMusicBusy = false;
      state.serverMusicBusyKind = '';
      state.serverMusicBusyLabel = '';
      if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
    }
  }
}

async function restartServerForMusic(s) {
  const serverId = s.id;
  if (state.serverMusicBusy) return;
  const ok = await askConfirm(
    '立即重启服务器？',
    '正在运行的服务器只在启动时读取全服音乐资源包，需要重启一次才能让新歌单生效。服务器里的玩家会被短暂断开。',
    '立即重启',
  );
  if (!ok || state.serverSelected !== serverId) return;
  state.serverMusicBusy = true;
  state.serverMusicBusyKind = 'restart';
  state.serverMusicBusyLabel = '正在重启…';
  if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
  try {
    await call('stop_server', { id: serverId });
    const status = await call('start_server', { id: serverId });
    if (state.serverSelected === serverId) {
      state.serverStatus = status;
      const item = serverById(serverId);
      if (item) item.status = status;
      state.serverWasReady = !!(status && status.ready);
      updateServerStatusUi();
      loadServerConsole(serverId).catch(() => {});
      startServerPolling();
    }
    toast('服务器正在重启，等待就绪后即可播放全服音乐…', 4200);
    try {
      const st = await call('server_music_state', { id: serverId });
      if (state.serverSelected === serverId) setServerMusicState(serverId, st);
    } catch (_) { /* 稍后刷新状态 */ }
  } catch (_) { /* call 已提示 */ }
  finally {
    if (state.serverSelected === serverId) {
      state.serverMusicBusy = false;
      state.serverMusicBusyKind = '';
      state.serverMusicBusyLabel = '';
      if (state.view === 'server' && state.serverTab === 'music') renderServerTab();
    }
  }
}

/* ---------------- 服务器 AI 修复 ---------------- */
function resetServerAi(id) {
  state.serverAi = {
    serverId: id || '',
    messages: [],
    input: '',
    loading: false,
    applying: false,
    extraFiles: [],
    context: null,
    contextTried: false,
    contextLoading: false,
    contextError: '',
    error: '',
    autoBackup: true,
    autoRestart: true,
  };
  return state.serverAi;
}

function ensureServerAi(id) {
  if (!state.serverAi || state.serverAi.serverId !== id) return resetServerAi(id);
  return state.serverAi;
}

const SERVER_AI_QUICK = [
  { label: '全面诊断', text: '请全面诊断这个服务器：检查最新日志、崩溃报告、配置和模组/插件列表，找出当前存在的问题，并给出可以直接应用的修复动作。' },
  { label: '分析最近崩溃', text: '请分析最近的崩溃报告和日志，找出崩溃的根本原因，并给出可以直接应用的修复动作。' },
  { label: '排查启动失败', text: '服务器启动失败或一直卡在启动中，请结合日志、配置和模组/插件排查原因，并给出可以直接应用的修复动作。' },
  { label: '模组 / 插件冲突', text: '请检查模组和插件列表以及日志里的报错，判断是否存在模组/插件冲突、缺少前置或版本不兼容，并给出可以直接应用的修复动作。' },
];

function serverAiActionText(action) {
  if (!action || !action.type) return '未知动作';
  if (action.type === 'set_properties') {
    const pairs = Object.entries(action.values || {}).map(([k, v]) => `${k}=${v}`);
    return pairs.length ? `修改 server.properties：${pairs.join('，')}` : '修改 server.properties';
  }
  if (action.type === 'set_file_enabled') {
    return `${action.enabled ? '启用' : '禁用'} ${action.folder || 'mods'}/${action.name || ''}`;
  }
  if (action.type === 'send_command') {
    return `发送控制台命令：${action.command || ''}`;
  }
  return `未知动作：${action.type}`;
}

function renderServerAiMessages() {
  const box = document.getElementById('srv-ai-messages');
  if (!box) return;
  const ai = state.serverAi;
  if (!ai) return;
  if (!ai.messages.length) {
    box.innerHTML = `<div class="server-ai-welcome">
      <div class="server-ai-welcome-icon">✦</div>
      <div class="server-ai-welcome-title">让我帮你排查并修复服务器问题</div>
      <div class="muted">已自动读取服务器目录里的最新日志、崩溃报告、server.properties、模组 / 插件列表和运行状态；也可以附加任意外部日志或崩溃报告。<br>点上方快捷诊断，或直接描述问题（例如：开服就崩溃、玩家进不来、卡顿、某个模组报错）。</div>
    </div>`;
    return;
  }
  box.innerHTML = ai.messages.map((msg, idx) => {
    if (msg.role === 'user') {
      return `<div class="server-ai-msg user">
        <div class="server-ai-msg-label">你</div>
        <div class="server-ai-bubble">${esc(msg.content || '')}</div>
      </div>`;
    }
    const actions = Array.isArray(msg.actions) ? msg.actions : [];
    let actionsHtml = '';
    if (actions.length) {
      actionsHtml = `<div class="server-ai-actions ${msg.applied ? 'applied' : ''}">
        <div class="server-ai-actions-title">${msg.applied ? `已应用 ${actions.length} 项修复` : `建议修复动作（${actions.length} 项）`}</div>
        ${actions.map((a) => `<div class="server-ai-action">
          <span class="server-ai-action-dot"></span>
          <div class="server-ai-action-body">
            <div class="server-ai-action-main">${esc(serverAiActionText(a))}</div>
            ${a.reason ? `<div class="server-ai-action-reason">${esc(a.reason)}</div>` : ''}
          </div>
        </div>`).join('')}
        ${msg.applied ? '' : `<div class="server-ai-apply-row">
          <label class="server-ai-check"><input type="checkbox" id="srv-ai-auto-backup" ${ai.autoBackup ? 'checked' : ''} /> 修复前自动备份</label>
          <label class="server-ai-check"><input type="checkbox" id="srv-ai-auto-restart" ${ai.autoRestart ? 'checked' : ''} /> 若运行中：停服修改后自动重启</label>
          <button class="btn btn-sm server-ai-apply" type="button" data-srv-ai-apply="${idx}" ${ai.applying ? 'disabled' : ''}>${ai.applying ? '正在应用…' : '应用修复'}</button>
        </div>`}
        ${msg.appliedNote ? `<div class="server-ai-applied-note">${esc(msg.appliedNote)}</div>` : ''}
      </div>`;
    }
    return `<div class="server-ai-msg ai">
      <div class="server-ai-msg-label">AI</div>
      <div class="server-ai-bubble ai-reply">${esc(msg.content || '')}</div>
      ${actionsHtml}
    </div>`;
  }).join('');
  const backup = document.getElementById('srv-ai-auto-backup');
  if (backup) backup.onchange = () => { ai.autoBackup = !!backup.checked; };
  const restart = document.getElementById('srv-ai-auto-restart');
  if (restart) restart.onchange = () => { ai.autoRestart = !!restart.checked; };
  box.querySelectorAll('[data-srv-ai-apply]').forEach((btn) => {
    btn.onclick = () => applyServerAiActions(Number(btn.dataset.srvAiApply));
  });
  box.scrollTop = box.scrollHeight;
}

function renderServerAi(body, s) {
  const ai = ensureServerAi(s.id);
  const cfg = state.config || {};
  const configured = !!(String(cfg.ai_endpoint || '').trim() && String(cfg.ai_model || '').trim());
  const ctx = ai.context;
  const itemsHtml = ctx && Array.isArray(ctx.items)
    ? ctx.items.map((it) => `<div class="server-ai-context-chip" title="${esc(it.detail || '')}">
        <span class="server-ai-context-label">${esc(it.label || '')}</span>
        <span class="server-ai-context-detail">${esc(it.detail || '')}</span>
      </div>`).join('')
    : '';
  const filesHtml = (ai.extraFiles || []).map((path) => {
    const found = ctx && Array.isArray(ctx.externalFiles)
      ? ctx.externalFiles.find((f) => f.path === path) : null;
    const name = found ? found.name : String(path).split(/[\\/]/).pop();
    const stateText = found ? (found.readable ? found.note : `无法读取：${found.note}`) : '待读取';
    const cls = found ? (found.readable ? 'ok' : 'bad') : '';
    return `<div class="server-ai-file ${cls}"><span class="server-ai-file-name" title="${esc(path)}">${esc(name)}</span><span class="server-ai-file-note">${esc(stateText)}</span></div>`;
  }).join('');
  body.innerHTML = `
    <div class="server-ai-layout">
      <div class="server-ai-context">
        <div class="server-ai-head">
          <div style="min-width:0;">
            <div class="server-ai-title">AI 服务器修复助手</div>
            <div class="muted server-ai-config-line">${configured
              ? `使用启动器 AI 设置：<b>${esc(cfg.ai_model || '')}</b> · ${esc(cfg.ai_endpoint || '')}`
              : '尚未配置 AI 接口（读取「启动器 AI 设置」）'}</div>
          </div>
          <div class="server-ai-head-actions">
            <button class="btn secondary btn-sm" id="srv-ai-config" type="button">${configured ? '修改 AI 设置' : '去配置 AI'}</button>
            <button class="btn secondary btn-sm" id="srv-ai-refresh-context" type="button" ${ai.contextLoading ? 'disabled' : ''}>${ai.contextLoading ? '读取中…' : '重新读取上下文'}</button>
          </div>
        </div>
        ${!configured ? `<div class="server-ai-warn">还没有配置 AI 接口。请先到「启动器 AI 设置」填写接口地址和模型名（API Key 可选）；服务器 AI 会直接读取那份配置，不需要重复填写。</div>` : ''}
        <div class="server-ai-context-body">
          ${ai.contextLoading && !ctx ? '<div class="loading-text">正在读取服务器日志、崩溃报告与配置…</div><div class="loading-bar"></div>' : ''}
          ${ai.contextError ? `<div class="server-ai-error">读取上下文失败：${esc(ai.contextError)}</div>` : ''}
          ${ctx ? `<div class="server-ai-context-summary">已读取 ${ctx.items ? ctx.items.length : 0} 类资料 · 约 ${ctx.totalChars || 0} 字符${ctx.generatedAt ? ' · ' + esc(ctx.generatedAt) : ''}</div>
            <div class="server-ai-context-items">${itemsHtml}</div>` : ''}
          ${!ctx && !ai.contextLoading && !ai.contextError ? '<div class="muted">点击「重新读取上下文」查看 AI 将读取哪些服务器资料。</div>' : ''}
        </div>
        <div class="server-ai-external">
          <div class="server-ai-external-head">
            <span class="server-ai-external-title">附加外部日志 / 崩溃报告（可选）</span>
            <div class="server-ai-external-actions">
              <button class="btn secondary btn-sm" id="srv-ai-pick-file" type="button">选择外部文件</button>
              ${(ai.extraFiles || []).length ? '<button class="btn secondary btn-sm" id="srv-ai-clear-files" type="button">清除</button>' : ''}
            </div>
          </div>
          <div class="muted server-ai-external-hint">自动读取服务器目录中的最新日志与 crash-reports；如果日志在别处（其他服务器目录、启动器外部、.gz 压缩日志），可以附加到这里，最多 4 个文件，每个只读取末尾部分。</div>
          ${filesHtml ? `<div class="server-ai-files">${filesHtml}</div>` : ''}
        </div>
      </div>
      <div class="server-ai-chat">
        <div class="server-ai-messages" id="srv-ai-messages"></div>
        ${ai.error ? `<div class="server-ai-error server-ai-chat-error">${esc(ai.error)}</div>` : ''}
        <div class="server-ai-quick">
          ${SERVER_AI_QUICK.map((q) => `<button class="btn secondary btn-sm" type="button" data-srv-ai-quick="${esc(q.text)}" ${ai.loading || !configured ? 'disabled' : ''}>${esc(q.label)}</button>`).join('')}
        </div>
        <div class="server-ai-input-row">
          <textarea id="srv-ai-input" placeholder="描述服务器遇到的问题，例如：开服就崩溃 / 玩家进不来 / 卡顿掉帧 / 模组报错…（Enter 发送，Shift+Enter 换行）" ${ai.loading ? 'disabled' : ''}>${esc(ai.input || '')}</textarea>
          <button class="btn" id="srv-ai-send" type="button" ${ai.loading || !configured ? 'disabled' : ''}>${ai.loading ? '分析中…' : '发送'}</button>
        </div>
        <div class="muted server-ai-foot">AI 只负责分析并给出修复动作；真正修改前会先弹窗确认，并可自动备份、停服修改后重启服务器。</div>
      </div>
    </div>`;

  renderServerAiMessages();

  const bind = (id, fn) => {
    const el = document.getElementById(id);
    if (el) el.onclick = fn;
  };
  bind('srv-ai-config', () => switchView('ai'));
  bind('srv-ai-refresh-context', () => loadServerAiContext(s.id, true));
  bind('srv-ai-pick-file', () => pickServerAiExternalFiles(s));
  bind('srv-ai-clear-files', async () => {
    ai.extraFiles = [];
    await loadServerAiContext(s.id, true);
  });
  const input = document.getElementById('srv-ai-input');
  if (input) {
    input.oninput = () => { ai.input = input.value; };
    input.onkeydown = (e) => {
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
        e.preventDefault();
        sendServerAi();
      }
    };
  }
  bind('srv-ai-send', () => sendServerAi());
  body.querySelectorAll('[data-srv-ai-quick]').forEach((btn) => {
    btn.onclick = () => sendServerAi(btn.dataset.srvAiQuick);
  });

  if (!ai.context && !ai.contextTried && !ai.contextLoading) {
    ai.contextTried = true;
    setTimeout(() => loadServerAiContext(s.id), 0);
  }
}

async function loadServerAiContext(id, force = false) {
  if (state.serverSelected !== id) return;
  const ai = ensureServerAi(id);
  if (ai.contextLoading) return;
  if (ai.context && !force) return;
  ai.contextLoading = true;
  ai.contextTried = true;
  ai.contextError = '';
  if (state.view === 'server' && state.serverSelected === id && state.serverTab === 'ai') renderServerTab();
  try {
    const ctx = await call('server_ai_context', { id, extraPaths: ai.extraFiles || [] });
    if (ai.serverId !== id) return;
    ai.context = ctx || null;
  } catch (err) {
    if (ai.serverId !== id) return;
    ai.contextError = typeof err === 'string' ? err : (err && err.message) || '读取失败';
  } finally {
    if (ai.serverId === id) {
      ai.contextLoading = false;
      if (state.view === 'server' && state.serverSelected === id && state.serverTab === 'ai') renderServerTab();
    }
  }
}

async function pickServerAiExternalFiles(s) {
  try {
    const options = {
      multiple: true,
      title: '选择外部日志或崩溃报告（最多 4 个）',
    };
    if (s && s.dir) options.defaultPath = s.dir;
    const picked = await invoke('plugin:dialog|open', { options });
    const paths = normalizeDialogPaths(picked);
    if (!paths.length) return;
    const ai = ensureServerAi(s.id);
    const merged = [...new Set([...(ai.extraFiles || []), ...paths])];
    if (merged.length > 4) toast('最多附加 4 个外部文件，只保留前 4 个', 4500);
    ai.extraFiles = merged.slice(0, 4);
    await loadServerAiContext(s.id, true);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '无法打开文件选择器';
    toast(msg, 6000);
  }
}

async function sendServerAi(presetText) {
  const id = state.serverSelected;
  const s = serverById(id);
  if (!s) return;
  const ai = ensureServerAi(id);
  if (ai.loading) return;
  const text = String(presetText != null ? presetText : (ai.input || '')).trim();
  if (!text) {
    toast('请先描述服务器遇到的问题，或点击快捷诊断', 3200);
    return;
  }
  const cfg = state.config || {};
  if (!String(cfg.ai_endpoint || '').trim() || !String(cfg.ai_model || '').trim()) {
    toast('请先在「启动器 AI 设置」中填写接口地址与模型名', 6000);
    return;
  }
  const history = ai.messages
    .filter((m) => m.role === 'user' || m.role === 'assistant')
    .map((m) => ({ role: m.role, content: m.content || '' }));
  ai.messages.push({ role: 'user', content: text });
  ai.input = '';
  ai.error = '';
  ai.loading = true;
  if (state.view === 'server' && state.serverSelected === id && state.serverTab === 'ai') renderServerTab();
  try {
    const res = await call('server_ai_chat', {
      id,
      message: text,
      history,
      extraPaths: ai.extraFiles || [],
    });
    if (state.serverAi !== ai) return;
    if (res && res.context) {
      ai.context = res.context;
      ai.contextTried = true;
    }
    ai.messages.push({
      role: 'assistant',
      content: (res && res.reply) || '（AI 没有返回文字说明）',
      actions: res && Array.isArray(res.actions) ? res.actions : [],
      applied: false,
      appliedNote: '',
    });
  } catch (err) {
    if (state.serverAi !== ai) return;
    // 请求失败时撤回这条用户消息并还原输入框，方便改完配置后直接重发。
    ai.messages.pop();
    ai.input = text;
    ai.error = typeof err === 'string' ? err : (err && err.message) || 'AI 请求失败';
  } finally {
    if (state.serverAi === ai) {
      ai.loading = false;
      if (state.view === 'server' && state.serverSelected === id && state.serverTab === 'ai') renderServerTab();
    }
  }
}

async function applyServerAiActions(index) {
  const id = state.serverSelected;
  const s = serverById(id);
  const ai = ensureServerAi(id);
  const msg = ai.messages[index];
  if (!s || !msg || !Array.isArray(msg.actions) || !msg.actions.length || ai.applying) return;
  const actions = msg.actions;
  const summary = actions.map((a, i) => `${i + 1}. ${serverAiActionText(a)}${a.reason ? `（${a.reason}）` : ''}`).join('\n');
  const extra = [
    ai.autoBackup ? '• 应用前自动创建服务器备份' : '• 不创建备份',
    ai.autoRestart
      ? '• 如果服务器正在运行：先自动停止，应用修改后再自动启动'
      : '• 如果服务器正在运行：不会自动重启，配置/模组修改需手动重启后生效',
  ].join('\n');
  const ok = await askConfirm(
    '应用 AI 修复？',
    `即将执行以下修改：\n${summary}\n\n${extra}\n\n确认应用这些修改吗？`,
    '应用修复',
  );
  if (!ok) return;
  ai.applying = true;
  ai.error = '';
  if (state.view === 'server' && state.serverSelected === id && state.serverTab === 'ai') renderServerTab();
  const steps = [];
  const statusNow = state.serverStatus || (s && s.status) || {};
  const wasRunning = !!statusNow.running;
  const changesConfigOrFiles = actions.some((a) => a.type === 'set_properties' || a.type === 'set_file_enabled');
  const willStop = wasRunning && ai.autoRestart && changesConfigOrFiles;
  let stoppedByApply = false;
  try {
    if (ai.autoBackup) {
      try {
        const backup = await call('create_server_backup', { id });
        steps.push(backup && backup.name ? `已创建备份 ${backup.name}` : '已创建备份');
      } catch (err) {
        const why = typeof err === 'string' ? err : (err && err.message) || '未知错误';
        throw new Error(`创建备份失败，已中止修复（未做任何修改）：${why}`);
      }
    }
    // 控制台命令：服务器运行中时先执行，再停服改配置。
    for (const a of actions) {
      if (a.type !== 'send_command') continue;
      if (wasRunning) {
        try {
          await call('send_server_command', { id, command: a.command });
          steps.push(`已发送命令：${a.command}`);
        } catch (err) {
          const why = typeof err === 'string' ? err : (err && err.message) || '发送失败';
          steps.push(`命令未执行（${a.command}）：${why}`);
        }
      } else {
        steps.push(`服务器未运行，跳过命令：${a.command}`);
      }
    }
    if (willStop) {
      await call('stop_server', { id });
      stoppedByApply = true;
      state.serverStatus = { ...(state.serverStatus || {}), running: false, ready: false, players: [], player_count: 0 };
      if (s) s.status = state.serverStatus;
      steps.push('已停止服务器');
    }
    for (const a of actions) {
      if (a.type === 'set_properties') {
        const values = a.values || {};
        if (!Object.keys(values).length) continue;
        await call('save_server_properties', { id, values });
        state.serverPropsLoaded = false;
        state.serverBackupsLoaded = false;
        steps.push(`已更新配置：${Object.entries(values).map(([k, v]) => `${k}=${v}`).join('，')}`);
      } else if (a.type === 'set_file_enabled') {
        await call('set_server_file_enabled', {
          id,
          folder: a.folder,
          name: a.name,
          enabled: !!a.enabled,
        });
        if (state.serverFilesLoaded) state.serverFilesLoaded[a.folder] = false;
        steps.push(`已${a.enabled ? '启用' : '禁用'} ${a.folder}/${a.name}`);
      }
    }
    if (stoppedByApply) {
      try {
        const st = await call('start_server', { id });
        state.serverStatus = st;
        if (s) s.status = st;
        state.serverWasReady = !!(st && st.ready);
        await loadServerConsole(id).catch(() => {});
        steps.push('已重新启动服务器');
        startServerPolling();
      } catch (err) {
        const why = typeof err === 'string' ? err : (err && err.message) || '未知错误';
        steps.push(`自动重启失败：${why}`);
      }
    } else if (wasRunning && !ai.autoRestart && changesConfigOrFiles) {
      steps.push('服务器仍在运行，配置/模组修改需要重启后生效');
    }
    msg.applied = true;
    msg.appliedNote = steps.join('；');
    await refreshServerStatus().catch(() => {});
    // 修改后重新读取上下文摘要，让上方“已读取资料”里的模组启用/禁用数量和配置项保持最新。
    await loadServerAiContext(id, true).catch(() => {});
    toast('AI 修复已应用', 4500);
  } catch (err) {
    const why = typeof err === 'string' ? err : (err && err.message) || '未知错误';
    ai.error = `应用修复失败：${why}${steps.length ? '（已完成：' + steps.join('；') + '）' : ''}`;
    toast(ai.error, 9000);
    await refreshServerStatus().catch(() => {});
  } finally {
    ai.applying = false;
    if (state.view === 'server' && state.serverSelected === id) render();
  }
}

async function sendServerCommand(input) {
  const s = serverById(state.serverSelected);
  if (!s || !input) return;
  const value = input.value.trim();
  if (!value) return;
  try {
    await call('send_server_command', { id: s.id, command: value });
    state.serverCmdHistory = state.serverCmdHistory.filter((cmd) => cmd !== value);
    state.serverCmdHistory.push(value);
    if (state.serverCmdHistory.length > 100) state.serverCmdHistory.shift();
    state.serverCmdIndex = -1;
    input.value = '';
  } catch (_) { /* call 已提示 */ }
}

function propValue(map, key, fallback = '') {
  return Object.prototype.hasOwnProperty.call(map, key) ? map[key] : fallback;
}

function serverPlayerChip(name, action, label) {
  return `<span class="server-player-chip">${esc(name)}<button class="server-chip-x" data-player-action="${esc(action)}" data-player-name="${esc(name)}" title="${esc(label)}">×</button></span>`;
}

function renderServerPlayers(body, s) {
  const p = state.serverPlayers || { whitelist: [], ops: [], banned: [], online: [], whitelist_enabled: false };
  const online = (p.online || []).length
    ? `<span class="server-player-online">在线：${p.online.map(esc).join('、')}</span>`
    : '<span class="muted">当前没有玩家在线</span>';
  body.innerHTML = `
    <div class="server-files-head">
      <div>
        <div class="panel-title">玩家管理</div>
        <div class="muted">白名单决定谁能进入；OP 拥有管理员权限；封禁会立即踢出并阻止再次进入。${online}</div>
      </div>
      <button class="btn secondary server-mini-btn" id="srv-players-refresh">刷新</button>
    </div>
    <div class="server-player-grid">
      <section class="server-player-card">
        <div class="server-player-title"><b>白名单</b><span class="muted">${(p.whitelist || []).length} 人</span></div>
        <label class="server-player-toggle"><input type="checkbox" id="srv-whitelist-toggle" ${p.whitelist_enabled ? 'checked' : ''}> 开启白名单（white-list）</label>
        <div class="server-player-list">${(p.whitelist || []).map((n) => serverPlayerChip(n, 'whitelist_remove', '移出白名单')).join('') || '<span class="server-empty-small">白名单为空。开启白名单后，只有这里的人能进。</span>'}</div>
        <div class="server-player-add"><input id="srv-whitelist-name" maxlength="16" placeholder="玩家名"><button class="btn server-mini-btn" id="srv-whitelist-add">添加</button></div>
      </section>
      <section class="server-player-card">
        <div class="server-player-title"><b>管理员 OP</b><span class="muted">${(p.ops || []).length} 人</span></div>
        <div class="server-player-list">${(p.ops || []).map((n) => serverPlayerChip(n, 'deop', '取消 OP')).join('') || '<span class="server-empty-small">还没有管理员。</span>'}</div>
        <div class="server-player-add"><input id="srv-op-name" maxlength="16" placeholder="玩家名"><button class="btn server-mini-btn" id="srv-op-add">设为 OP</button></div>
      </section>
      <section class="server-player-card">
        <div class="server-player-title"><b>封禁名单</b><span class="muted">${(p.banned || []).length} 人</span></div>
        <div class="server-player-list">${(p.banned || []).map((n) => serverPlayerChip(n, 'unban', '解除封禁')).join('') || '<span class="server-empty-small">没有被封禁的玩家。</span>'}</div>
        <div class="server-player-add"><input id="srv-ban-name" maxlength="16" placeholder="玩家名"><input id="srv-ban-reason" maxlength="80" placeholder="原因（可选）"><button class="btn danger server-mini-btn" id="srv-ban-add">封禁</button></div>
      </section>
    </div>
    <div class="muted" style="margin-top:10px;">服务器停止时直接修改 whitelist.json / ops.json / banned-players.json；正版模式会向 Mojang 查询 UUID，离线模式使用离线 UUID。</div>`;
  const refresh = document.getElementById('srv-players-refresh');
  if (refresh) refresh.onclick = () => { state.serverPlayersLoaded = false; renderServerTab(); };
  const toggle = document.getElementById('srv-whitelist-toggle');
  if (toggle) toggle.onchange = async () => {
    try {
      state.serverPlayers = await call('set_server_whitelist', { id: s.id, enabled: toggle.checked });
      state.serverPlayersLoaded = true;
      renderServerTab();
      toast(toggle.checked ? '白名单已开启' : '白名单已关闭', 2500);
    } catch (_) { toggle.checked = !toggle.checked; }
  };
  const addPlayer = async (inputId, action, reasonId = '') => {
    const input = document.getElementById(inputId);
    const name = input ? input.value.trim() : '';
    if (!name) { toast('请先填写玩家名', 2500); return; }
    const reason = reasonId ? (document.getElementById(reasonId)?.value || '') : '';
    await runServerPlayerAction(s, action, name, reason);
  };
  const whitelistAdd = document.getElementById('srv-whitelist-add');
  if (whitelistAdd) whitelistAdd.onclick = () => addPlayer('srv-whitelist-name', 'whitelist_add');
  const opAdd = document.getElementById('srv-op-add');
  if (opAdd) opAdd.onclick = () => addPlayer('srv-op-name', 'op');
  const banAdd = document.getElementById('srv-ban-add');
  if (banAdd) banAdd.onclick = () => addPlayer('srv-ban-name', 'ban', 'srv-ban-reason');
  body.querySelectorAll('[data-player-action]').forEach((el) => {
    el.onclick = () => runServerPlayerAction(s, el.dataset.playerAction, el.dataset.playerName);
  });
}

async function runServerPlayerAction(s, action, name, reason = '') {
  const labels = {
    whitelist_add: '已加入白名单',
    whitelist_remove: '已移出白名单',
    op: '已设为 OP',
    deop: '已取消 OP',
    ban: '已封禁',
    unban: '已解除封禁',
  };
  try {
    state.serverPlayers = await call('server_player_action', {
      id: s.id,
      action,
      name,
      reason: reason || null,
    });
    state.serverPlayersLoaded = true;
    renderServerTab();
    toast(labels[action] || '玩家操作已完成', 2500);
  } catch (_) { /* call 已提示 */ }
}

function renderServerBackups(body, s) {
  const list = state.serverBackups || [];
  const rows = list.map((b) => `
    <div class="server-backup-row">
      <div class="server-backup-main">
        <b>${esc(b.name)}</b>
        <span class="muted">${b.created_at ? new Date(Number(b.created_at)).toLocaleString() : '时间未知'} · ${formatBytes(b.size)}</span>
      </div>
      <div class="server-backup-actions">
        <button class="btn secondary server-mini-btn" data-backup-restore="${esc(b.name)}">恢复</button>
        <button class="btn danger server-mini-btn" data-backup-delete="${esc(b.name)}">删除</button>
      </div>
    </div>`).join('');
  body.innerHTML = `
    <div class="server-files-head">
      <div>
        <div class="panel-title">服务器备份</div>
        <div class="muted">备份包含世界、模组、插件和配置，不包含服务端 jar 与日志。恢复前会自动再备份一次当前状态。</div>
      </div>
      <div class="server-files-actions">
        <button class="btn" id="srv-backup-now">立即备份</button>
        <button class="btn secondary" id="srv-backup-refresh">刷新</button>
      </div>
    </div>
    <div class="server-backup-list">${rows || '<div class="server-empty-small">还没有备份。点“立即备份”保存当前世界。</div>'}</div>
    <div class="muted" style="margin-top:10px;">恢复会覆盖同名文件，并清空备份中存在的世界 / 模组 / 插件目录。建议先停止服务器再恢复。</div>`;
  const now = document.getElementById('srv-backup-now');
  if (now) now.onclick = async () => {
    now.disabled = true;
    now.textContent = '备份中…';
    try {
      await call('create_server_backup', { id: s.id });
      state.serverBackups = await call('list_server_backups', { id: s.id });
      state.serverBackupsLoaded = true;
      renderServerTab();
      toast('服务器备份完成', 3000);
    } catch (_) {
      now.disabled = false;
      now.textContent = '立即备份';
    }
  };
  const refresh = document.getElementById('srv-backup-refresh');
  if (refresh) refresh.onclick = () => { state.serverBackupsLoaded = false; renderServerTab(); };
  body.querySelectorAll('[data-backup-restore]').forEach((el) => {
    el.onclick = async () => {
      const name = el.dataset.backupRestore;
      const ok = await askConfirm('恢复这个备份？', `将用 ${name} 覆盖当前世界、模组和配置。恢复前会自动备份当前状态，但仍建议先确认服务器已停止。`, '恢复');
      if (!ok) return;
      try {
        await call('restore_server_backup', { id: s.id, name });
        state.serverBackupsLoaded = false;
        state.serverFilesLoaded = { mods: false, plugins: false };
        state.serverPropsLoaded = false;
        await loadServers(s.id);
        toast('备份已恢复', 3500);
      } catch (_) { /* call 已提示 */ }
    };
  });
  body.querySelectorAll('[data-backup-delete]').forEach((el) => {
    el.onclick = async () => {
      const name = el.dataset.backupDelete;
      const ok = await askConfirm('删除备份？', `将删除 ${name}，无法恢复。`, '删除');
      if (!ok) return;
      try {
        await call('delete_server_backup', { id: s.id, name });
        state.serverBackups = await call('list_server_backups', { id: s.id });
        renderServerTab();
        toast('备份已删除', 2500);
      } catch (_) { /* call 已提示 */ }
    };
  });
}

function serverLanHtml(s) {
  const status = state.serverStatus || s.status || {};
  const info = state.serverRoomInfo && state.serverRoomInfo.server_id === s.id ? state.serverRoomInfo : null;
  const guest = state.serverGuestRoom;
  const ready = !!status.ready && !!status.running;
  const running = !!status.running;
  const roomBlock = info
    ? `<div class="lan-result-label">服务器邀请码（发给朋友）</div>
       <div class="lan-code">${esc(info.room)}</div>
       <div class="lan-actions">
         <button class="btn" id="srv-lan-copy">复制邀请码</button>
         <button class="btn secondary" id="srv-lan-reset">结束服务器房间</button>
       </div>
       <div class="dim" style="margin-top:8px;">朋友在「联机」页加入这个邀请码后，在多人游戏里直接连接 <b>${esc(info.port === 25565 ? '127.0.0.1' : `127.0.0.1:${info.port}`)}</b>。</div>`
    : `<div class="dim">${running ? (ready ? '服务器已就绪，可以创建 P2P 联机房间。' : '服务器正在启动，等控制台出现 Done 后再创建房间。') : '服务器还没有启动；先启动服务器并等待就绪。'}</div>
       <div class="lan-actions">
         <button class="btn" id="srv-lan-create" ${ready ? '' : 'disabled'}>创建服务器联机房间</button>
       </div>`;
  const guestBlock = guest && guest.state === 'guest-ok'
    ? `<div class="lan-status-line"><span class="lan-dot live"></span> 已加入服务器房间</div>
       <div class="lan-result-label">在多人游戏里直接连接</div>
       <div class="lan-code small">${esc(guest.url || '127.0.0.1')}</div>
       <div class="lan-actions">
         <button class="btn" id="srv-lan-copy-url">复制直连地址</button>
         <button class="btn secondary" id="srv-lan-leave">离开房间</button>
       </div>`
    : `<div class="dim">输入服主发来的邀请码。加入后不需要安装对应服务端，直接在多人游戏里连接显示的地址。</div>
       <div class="field" style="margin-top:8px;">
         <label>服务器邀请码</label>
         <input type="text" id="srv-lan-invite" maxlength="30" spellcheck="false" placeholder="U/XXXX-XXXX-XXXX-XXXX" autocomplete="off" />
       </div>
       <div class="lan-actions"><button class="btn" id="srv-lan-join">加入服务器房间</button></div>`;
  return `
    <div class="server-lan-panel">
      <div style="display:flex;align-items:flex-start;justify-content:space-between;gap:12px;flex-wrap:wrap;">
        <div>
          <div class="panel-title" style="font-size:15px;">服务器联机</div>
          <div class="muted" style="margin-top:4px;">把独立服务端通过 P2P 分享给朋友，不需要公网 IP 或端口映射；游戏流量点对点直连。</div>
        </div>
        <span class="lan-badge">独立服务端 · 非局域网世界</span>
      </div>
      <div class="server-lan-grid">
        <section class="server-lan-card">
          <h3>我是服主</h3>
          <div class="dim">当前服务端：<b>${esc(s.name)}</b> · MC ${esc(s.mc_version)} · 端口 ${esc(s.port)}</div>
          ${roomBlock}
        </section>
        <section class="server-lan-card">
          <h3>加入服务器房间</h3>
          ${guestBlock}
        </section>
      </div>
      <div class="dim" style="margin-top:10px;">同一时间只能有一个联机房间。若联机页已经开了局域网世界房间，请先结束它再创建服务器房间。</div>
    </div>`;
}

function bindServerLanTab(s) {
  const body = document.getElementById('server-tab-body');
  if (!body) return;
  const create = body.querySelector('#srv-lan-create');
  if (create) create.onclick = () => createServerRoom(s, create);
  const copy = body.querySelector('#srv-lan-copy');
  if (copy) copy.onclick = () => copyLanText((state.serverRoomInfo && state.serverRoomInfo.room) || '', '服务器邀请码已复制');
  const reset = body.querySelector('#srv-lan-reset');
  if (reset) reset.onclick = () => resetServerRoom(s, reset);
  const join = body.querySelector('#srv-lan-join');
  if (join) join.onclick = () => joinServerRoom(join);
  const invite = body.querySelector('#srv-lan-invite');
  if (invite) {
    invite.addEventListener('input', () => { invite.value = invite.value.toUpperCase(); });
    invite.addEventListener('keydown', (e) => { if (e.key === 'Enter') joinServerRoom(join); });
  }
  const copyUrl = body.querySelector('#srv-lan-copy-url');
  if (copyUrl) copyUrl.onclick = () => copyLanText((state.serverGuestRoom && state.serverGuestRoom.url) || '127.0.0.1', '直连地址已复制');
  const leave = body.querySelector('#srv-lan-leave');
  if (leave) leave.onclick = () => resetServerRoom(s, leave);
  // 从后台读取一次真实房间状态，避免重开页面后看不到已经存在的邀请码。
  call('lan_server_room_info', { serverId: s.id }).then((info) => {
    const old = state.serverRoomInfo;
    const same = JSON.stringify(info || null) === JSON.stringify(old || null);
    state.serverRoomInfo = info || null;
    if (!same && state.serverTab === 'lan' && state.serverSelected === s.id) renderServerTab();
  }).catch(() => {});
}

async function ensureLanForServer() {
  const runtime = await call('lan_ensure_started');
  state.lan.runtime = runtime;
  return runtime;
}

function lanPlayerName() {
  const acc = state.accounts.find((a) => a.selected) || state.accounts[0];
  return state.lan.player || (acc && acc.name) || 'Player';
}

async function createServerRoom(s, btn) {
  const status = state.serverStatus || s.status || {};
  if (!status.ready) {
    toast('服务器还没就绪，请等控制台出现 Done 后再创建联机房间', 6000);
    return;
  }
  if (btn) { btn.disabled = true; btn.textContent = '正在准备联机内核…'; }
  try {
    await ensureLanForServer();
    if (btn) btn.textContent = '正在扫描服务器端口…';
    const snap = await call('lan_create_server_room', { serverId: s.id, player: lanPlayerName() });
    state.serverRoomInfo = {
      server_id: s.id,
      room: snap.room,
      port: snap.port || s.port,
      created_at: Math.floor(Date.now() / 1000),
    };
    renderServerTab();
    toast('服务器联机房间已创建，把邀请码发给朋友', 7000);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '创建服务器房间失败';
    toast(msg, 9000);
    if (btn) { btn.disabled = false; btn.textContent = '创建服务器联机房间'; }
  }
}

async function resetServerRoom(s, btn) {
  if (btn) { btn.disabled = true; btn.textContent = '正在结束…'; }
  try {
    await call('lan_reset');
  } catch (_) { /* 内核可能已经停止；仍然清理界面 */ }
  state.serverRoomInfo = null;
  state.serverGuestRoom = null;
  renderServerTab();
  toast('服务器联机房间已结束', 4000);
}

async function joinServerRoom(btn) {
  const input = document.getElementById('srv-lan-invite');
  const room = ((input && input.value) || '').trim();
  if (!room) {
    toast('请先输入服主发来的邀请码');
    return;
  }
  if (btn) { btn.disabled = true; btn.textContent = '正在准备联机内核…'; }
  try {
    await ensureLanForServer();
    if (btn) btn.textContent = '正在连接…';
    const snap = await call('lan_join_room', { room, player: lanPlayerName() });
    state.serverGuestRoom = snap;
    renderServerTab();
    toast('已加入服务器房间，按页面上的地址直接连接', 8000);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '加入服务器房间失败';
    toast(msg, 9000);
    if (btn) { btn.disabled = false; btn.textContent = '加入服务器房间'; }
  }
}

function renderServerConfig(body, s) {
  const map = {};
  (state.serverProps || []).forEach((p) => { if (p && p.key) map[p.key] = p.value; });
  const v = (key, fallback = '') => esc(propValue(map, key, fallback));
  const selected = (key, value, fallback) => propValue(map, key, fallback) === value ? 'selected' : '';
  body.innerHTML = `
    <div class="server-config-head">
      <div>
        <div class="panel-title">server.properties</div>
        <div class="muted">保存时会保留文件里的注释和键顺序；改端口后需要重启服务器才会生效。</div>
      </div>
      <button class="btn secondary server-mini-btn" id="srv-open-config-dir">打开目录</button>
    </div>
    <div class="server-form-grid">
      <div class="field"><label>MOTD（服务器列表显示的欢迎语）</label><input id="srv-prop-motd" value="${v('motd', s.name)}"></div>
      <div class="field"><label>端口 server-port</label><input id="srv-prop-port" type="number" min="1" max="65535" value="${v('server-port', s.port)}"></div>
      <div class="field"><label>最大玩家数 max-players</label><input id="srv-prop-max" type="number" min="1" max="1000" value="${v('max-players', s.max_players || 20)}"></div>
      <div class="field"><label>正版验证 online-mode</label><select id="srv-prop-online"><option value="false" ${selected('online-mode', 'false', 'false')}>关闭（离线也可进）</option><option value="true" ${selected('online-mode', 'true', 'false')}>开启（仅正版账号）</option></select></div>
      <div class="field"><label>难度 difficulty</label><select id="srv-prop-difficulty"><option value="peaceful" ${selected('difficulty', 'peaceful', 'easy')}>和平</option><option value="easy" ${selected('difficulty', 'easy', 'easy')}>简单</option><option value="normal" ${selected('difficulty', 'normal', 'easy')}>普通</option><option value="hard" ${selected('difficulty', 'hard', 'easy')}>困难</option></select></div>
      <div class="field"><label>游戏模式 gamemode</label><select id="srv-prop-gamemode"><option value="survival" ${selected('gamemode', 'survival', 'survival')}>生存</option><option value="creative" ${selected('gamemode', 'creative', 'survival')}>创造</option><option value="adventure" ${selected('gamemode', 'adventure', 'survival')}>冒险</option><option value="spectator" ${selected('gamemode', 'spectator', 'survival')}>旁观</option></select></div>
      <div class="field"><label>世界名称 level-name</label><input id="srv-prop-level" value="${v('level-name', 'world')}"></div>
      <div class="field"><label>视距 view-distance</label><input id="srv-prop-view" type="number" min="3" max="32" value="${v('view-distance', '10')}"></div>
      <div class="field"><label>模拟距离 simulation-distance</label><input id="srv-prop-sim" type="number" min="3" max="32" value="${v('simulation-distance', '10')}"></div>
      <div class="field"><label>PvP</label><select id="srv-prop-pvp"><option value="true" ${selected('pvp', 'true', 'true')}>开启</option><option value="false" ${selected('pvp', 'false', 'true')}>关闭</option></select></div>
      <div class="field"><label>允许飞行 allow-flight</label><select id="srv-prop-fly"><option value="false" ${selected('allow-flight', 'false', 'false')}>关闭</option><option value="true" ${selected('allow-flight', 'true', 'false')}>开启</option></select></div>
      <div class="field"><label>白名单 white-list</label><select id="srv-prop-white"><option value="false" ${selected('white-list', 'false', 'false')}>关闭</option><option value="true" ${selected('white-list', 'true', 'false')}>开启</option></select></div>
      <div class="field"><label>命令方块 enable-command-block</label><select id="srv-prop-cmd"><option value="false" ${selected('enable-command-block', 'false', 'false')}>关闭</option><option value="true" ${selected('enable-command-block', 'true', 'false')}>开启</option></select></div>
      <div class="field"><label>出生点保护 spawn-protection</label><input id="srv-prop-spawn" type="number" min="0" max="256" value="${v('spawn-protection', '16')}"></div>
      <div class="field"><label>挂机踢出 player-idle-timeout（分钟，0=不踢）</label><input id="srv-prop-idle" type="number" min="0" max="1000" value="${v('player-idle-timeout', '0')}"></div>
    </div>
    <label class="server-eula-line"><input type="checkbox" id="srv-prop-eula" ${s.eula ? 'checked' : ''}> 我已阅读并同意 Minecraft EULA（https://aka.ms/MinecraftEULA）</label>
    <div class="server-config-actions">
      <button class="btn" id="srv-config-save">保存设置</button>
      <span class="muted" id="srv-config-status">${s.eula ? '' : '需要勾选 EULA 才能启动服务器'}</span>
    </div>`;
  const save = document.getElementById('srv-config-save');
  if (save) save.onclick = () => saveServerConfig(s);
  const open = document.getElementById('srv-open-config-dir');
  if (open) open.onclick = () => call('open_server_folder', { id: s.id }).catch(() => {});
}

async function saveServerConfig(s) {
  const val = (id) => document.getElementById(id)?.value ?? '';
  const values = {
    'motd': val('srv-prop-motd'),
    'server-port': val('srv-prop-port'),
    'max-players': val('srv-prop-max'),
    'online-mode': val('srv-prop-online'),
    'difficulty': val('srv-prop-difficulty'),
    'gamemode': val('srv-prop-gamemode'),
    'level-name': val('srv-prop-level'),
    'view-distance': val('srv-prop-view'),
    'simulation-distance': val('srv-prop-sim'),
    'pvp': val('srv-prop-pvp'),
    'allow-flight': val('srv-prop-fly'),
    'white-list': val('srv-prop-white'),
    'enable-command-block': val('srv-prop-cmd'),
    'spawn-protection': val('srv-prop-spawn'),
    'player-idle-timeout': val('srv-prop-idle'),
  };
  const eula = !!document.getElementById('srv-prop-eula')?.checked;
  const port = Number(values['server-port']);
  if (!Number.isInteger(port) || port < 1 || port > 65535) { toast('端口必须在 1–65535 之间'); return; }
  try {
    if (eula !== !!s.eula) {
      const view = await call('set_server_eula', { id: s.id, accepted: eula });
      Object.assign(s, view);
    }
    const view = await call('save_server_properties', { id: s.id, values });
    Object.assign(s, view.server || view);
    if (view.status) state.serverStatus = view.status;
    state.serverPropsLoaded = false;
    toast('服务器设置已保存', 3000);
    render();
  } catch (_) { /* call 已提示 */ }
}

function renderServerFiles(body, s, folder) {
  const list = state.serverFiles[folder] || [];
  const isPlugin = folder === 'plugins';
  const rows = list.map((f) => `
    <div class="server-file-row">
      <label class="server-file-toggle"><input type="checkbox" data-srv-file="${esc(f.name)}" ${f.enabled ? 'checked' : ''}><span>${esc(f.name)}</span></label>
      <span class="muted">${formatBytes(f.size || 0)}</span>
      <button class="btn secondary server-mini-btn" data-srv-file-del="${esc(f.name)}">删除</button>
    </div>`).join('');
  body.innerHTML = `
    <div class="server-files-head">
      <div>
        <div class="panel-title">${isPlugin ? '插件 plugins/' : '模组 mods/'}</div>
        <div class="muted">${isPlugin ? 'Paper 服务端使用 plugins 目录；原版/Forge/NeoForge/Quilt 通常不需要插件。' : 'Fabric / Forge / NeoForge / Quilt 服务端使用 mods 目录；原版/Paper 不使用模组。'}</div>
      </div>
      <div class="server-files-actions">
        <button class="btn" id="srv-import-files">导入 jar</button>
        <button class="btn secondary" id="srv-files-refresh">刷新</button>
        <button class="btn secondary" id="srv-open-files">打开目录</button>
      </div>
    </div>
    <div class="server-file-list">${rows || `<div class="server-empty-small">${isPlugin ? '还没有插件。' : '还没有模组。'}点“导入 jar”从本地添加。</div>`}</div>
    <div class="muted" style="margin-top:10px;">启用/禁用会把文件在 .jar 和 .jar.disabled 之间切换；删除不可恢复。</div>`;
  const importBtn = document.getElementById('srv-import-files');
  if (importBtn) importBtn.onclick = () => importServerFiles(s, folder);
  const refreshBtn = document.getElementById('srv-files-refresh');
  if (refreshBtn) refreshBtn.onclick = () => { state.serverFilesLoaded[folder] = false; renderServerTab(); };
  const openBtn = document.getElementById('srv-open-files');
  if (openBtn) openBtn.onclick = () => call('open_server_folder', { id: s.id }).catch(() => {});
  body.querySelectorAll('[data-srv-file]').forEach((el) => {
    el.onchange = async () => {
      try {
        await call('set_server_file_enabled', { id: s.id, folder, name: el.dataset.srvFile, enabled: el.checked });
        state.serverFilesLoaded[folder] = false;
        renderServerTab();
      } catch (_) { el.checked = !el.checked; }
    };
  });
  body.querySelectorAll('[data-srv-file-del]').forEach((el) => {
    el.onclick = async () => {
      const name = el.dataset.srvFileDel;
      const ok = await askConfirm('删除文件？', `将从服务器 ${folder}/ 删除 ${name}，无法恢复。`, '删除');
      if (!ok) return;
      try {
        await call('delete_server_file', { id: s.id, folder, name });
        state.serverFilesLoaded[folder] = false;
        renderServerTab();
      } catch (_) { /* call 已提示 */ }
    };
  });
}

async function importServerFiles(s, folder) {
  let paths = [];
  try {
    const picked = await invoke('plugin:dialog|open', {
      options: {
        multiple: true,
        directory: false,
        title: folder === 'plugins' ? '选择服务器插件 jar' : '选择服务器模组 jar',
        filters: [{ name: 'Minecraft jar', extensions: ['jar'] }],
      },
    });
    paths = normalizeDialogPaths(picked);
  } catch (_) {
    const manual = window.prompt('无法打开文件选择器，请填写 jar 绝对路径（多个用换行分隔）：');
    paths = manual ? manual.split(/\r?\n/).filter(Boolean) : [];
  }
  if (!paths.length) return;
  try {
    const imported = await call('import_server_files', { id: s.id, folder, paths });
    toast(`已导入 ${imported.length} 个文件`, 3000);
    state.serverFilesLoaded[folder] = false;
    renderServerTab();
  } catch (_) { /* call 已提示 */ }
}

async function openServerCreate() {
  if (document.getElementById('server-modal-mask')) return;
  const fallbackVersion = (state.localVersions[0] && state.localVersions[0].mc_version) || '1.21.4';
  const commonVersions = ['1.21.8', '1.21.4', '1.21.1', '1.20.6', '1.20.1', '1.19.2', '1.18.2', '1.16.5', '1.12.2'];
  const knownVersions = state.serverVersions || [];
  const currentReleases = knownVersions.filter((v) => v && (v.version_type === 'release' || v.versionType === 'release'));
  const initialList = currentReleases.length ? currentReleases : (knownVersions.length ? knownVersions : commonVersions.map((id) => ({ id })));
  const options = initialList.slice(0, 80)
    .map((v) => `<option value="${esc(v.id)}">${esc(v.id)}</option>`).join('');
  const mask = document.createElement('div');
  mask.id = 'server-modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card server-create-card">
      <div class="modal-title">新建服务器</div>
      <div class="modal-body server-create-body">
        <div class="server-form-grid">
          <div class="field"><label>服务器名称</label><input id="srv-create-name" maxlength="48" placeholder="例如 和朋友一起玩"></div>
          <div class="field"><label>Minecraft 版本</label><select id="srv-create-version">${options || `<option value="${esc(fallbackVersion)}">${esc(fallbackVersion)}</option>`}</select></div>
          <div class="field"><label>服务端类型</label><select id="srv-create-loader">
            <option value="vanilla">原版 Vanilla（官方服务端）</option>
            <option value="paper">Paper（推荐，插件服）</option>
            <option value="fabric">Fabric（模组服）</option>
            <option value="forge">Forge（模组服）</option>
            <option value="neoforge">NeoForge（模组服）</option>
            <option value="quilt">Quilt（模组服）</option>
            <option value="custom">自定义 server.jar</option>
          </select></div>
          <div class="field" id="srv-create-port-field"><label>端口（默认 25565）</label><input id="srv-create-port" type="number" min="1" max="65535" value="25565"></div>
          <div class="field"><label>正版验证</label><select id="srv-create-online"><option value="false" selected>关闭（离线账号也能进）</option><option value="true">开启（仅正版）</option></select></div>
          <div class="field"><label>最大玩家数</label><input id="srv-create-max" type="number" min="1" max="1000" value="20"></div>
          <div class="field"><label>最小内存 MB</label><input id="srv-create-min" type="number" min="512" max="65536" value="1024"></div>
          <div class="field"><label>最大内存 MB</label><input id="srv-create-maxmem" type="number" min="512" max="65536" value="4096"></div>
          <div class="field server-span-2" id="srv-create-jar-field" style="display:none;"><label>自定义 server.jar 路径</label><div class="server-path-row"><input id="srv-create-jar" placeholder="选择本地 server.jar，或用任意服务端核心"><button class="btn secondary server-mini-btn" id="srv-create-pick-jar">选择</button></div></div>
          <div class="field server-span-2"><label>JVM 参数（可选，空格分隔）</label><input id="srv-create-jvm" placeholder="例如 -XX:+UseG1GC"></div>
        </div>
        <label class="server-eula-line"><input type="checkbox" id="srv-create-eula"> 我已阅读并同意 Minecraft EULA（https://aka.ms/MinecraftEULA）</label>
        <div class="server-create-note muted">原版 / Paper / Fabric / Forge / NeoForge / Quilt 会自动下载并安装对应服务端；Forge / NeoForge 自动选择该 Minecraft 版本的推荐或最新稳定版。</div>
        <div class="server-create-status"><span class="muted" id="srv-create-progress-text">等待创建…</span><div class="server-progress-track"><div id="srv-create-progress-bar" class="server-progress-bar" style="width:0%"></div></div></div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="srv-create-cancel">取消</button>
        <button class="btn" id="srv-create-submit">创建服务器</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const versionSelect = document.getElementById('srv-create-version');
  if (versionSelect) {
    versionSelect.dataset.auto = '1';
    versionSelect.onchange = () => { versionSelect.dataset.auto = '0'; };
  }
  if (!knownVersions.length) {
    call('get_manifest').then((list) => {
      state.serverVersions = list || [];
      const select = document.getElementById('srv-create-version');
      if (!select || select.dataset.auto !== '1' || !state.serverVersions.length) return;
      const releases = state.serverVersions.filter((v) => v && (v.version_type === 'release' || v.versionType === 'release'));
      const source = releases.length ? releases : state.serverVersions;
      const html = source.slice(0, 80).map((v) => `<option value="${esc(v.id)}">${esc(v.id)}</option>`).join('');
      const previous = select.value;
      select.innerHTML = html || `<option value="${esc(fallbackVersion)}">${esc(fallbackVersion)}</option>`;
      if ([...select.options].some((o) => o.value === previous)) select.value = previous;
    }).catch(() => {});
  }
  const onKey = (e) => { if (e.key === 'Escape') close(); };
  const close = () => {
    document.removeEventListener('keydown', onKey);
    mask.remove();
  };
  document.addEventListener('keydown', onKey);
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  document.getElementById('srv-create-cancel').onclick = close;
  const loader = document.getElementById('srv-create-loader');
  const jarField = document.getElementById('srv-create-jar-field');
  loader.onchange = () => { jarField.style.display = loader.value === 'custom' ? '' : 'none'; };
  const pickJar = document.getElementById('srv-create-pick-jar');
  pickJar.onclick = async () => {
    try {
      const picked = await invoke('plugin:dialog|open', {
        options: { multiple: false, directory: false, title: '选择服务端 jar', filters: [{ name: 'Minecraft 服务端 jar', extensions: ['jar'] }] },
      });
      const path = normalizeDialogPaths(picked)[0] || '';
      if (path) document.getElementById('srv-create-jar').value = path;
    } catch (_) {
      const manual = window.prompt('请填写服务端 jar 绝对路径：');
      if (manual) document.getElementById('srv-create-jar').value = manual.trim();
    }
  };
  document.getElementById('srv-create-submit').onclick = async () => {
    const name = document.getElementById('srv-create-name').value.trim();
    const mcVersion = document.getElementById('srv-create-version').value;
    const loaderValue = loader.value;
    const jarPath = document.getElementById('srv-create-jar').value.trim();
    const eula = document.getElementById('srv-create-eula').checked;
    if (!name) { toast('请填写服务器名称'); return; }
    if (loaderValue === 'custom' && !jarPath) { toast('请选择自定义 server.jar'); return; }
    if (!eula) { toast('请先勾选同意 Minecraft EULA'); return; }
    const submit = document.getElementById('srv-create-submit');
    submit.disabled = true;
    submit.textContent = '创建中…';
    const setProgress = (text, pct) => {
      const t = document.getElementById('srv-create-progress-text');
      const bar = document.getElementById('srv-create-progress-bar');
      if (t) t.textContent = text;
      if (bar && pct != null) bar.style.width = `${Math.max(2, Math.min(100, pct))}%`;
    };
    setProgress('正在准备服务端…', 3);
    try {
      const view = await call('create_server', {
        options: {
          name,
          mc_version: mcVersion,
          loader: loaderValue,
          port: Number(document.getElementById('srv-create-port').value) || 25565,
          max_players: Number(document.getElementById('srv-create-max').value) || 20,
          online_mode: document.getElementById('srv-create-online').value === 'true',
          min_memory_mb: Number(document.getElementById('srv-create-min').value) || 1024,
          max_memory_mb: Number(document.getElementById('srv-create-maxmem').value) || 4096,
          jvm_args: document.getElementById('srv-create-jvm').value.trim(),
          eula: true,
          jar_path: jarPath,
        },
      });
      close();
      toast('服务器创建完成', 3000);
      state.serverSelected = view.id;
      state.serverTab = 'console';
      state.serverPropsLoaded = false;
      state.serverFilesLoaded = { mods: false, plugins: false };
      state.serverBackupsLoaded = false;
      state.serverPlayersLoaded = false;
      await loadServers(view.id);
    } catch (_) {
      submit.disabled = false;
      submit.textContent = '创建服务器';
      setProgress('创建失败，请查看提示后重试', 0);
    }
  };
}


async function openServerImport(presetDir = '') {
  if (document.getElementById('server-modal-mask')) return;
  let dir = String(presetDir || '').trim();
  if (!dir) {
    try {
      const picked = await invoke('plugin:dialog|open', {
        options: { multiple: false, directory: true, title: '选择已有的 Minecraft 服务器目录' },
      });
      dir = normalizeDialogPaths(picked)[0] || '';
    } catch (_) {
      const manual = window.prompt('无法打开文件夹选择器，请填写已有 Minecraft 服务器目录的完整路径：');
      dir = manual ? manual.trim() : '';
    }
  }
  if (!dir) return;
  let preview;
  try {
    preview = await call('inspect_external_server', { dir });
  } catch (_) { return; }

  const loaderOptions = [
    ['vanilla', '原版 Vanilla（官方服务端）'],
    ['paper', 'Paper / Spigot / Purpur（插件服）'],
    ['fabric', 'Fabric（模组服）'],
    ['forge', 'Forge（模组服）'],
    ['neoforge', 'NeoForge（模组服）'],
    ['quilt', 'Quilt（模组服）'],
    ['custom', '自定义 server.jar'],
  ].map(([v, label]) => `<option value="${v}" ${v === preview.loader ? 'selected' : ''}>${label}</option>`).join('');

  const jarOptions = [];
  if (preview.uses_args) {
    jarOptions.push(`<option value="" ${preview.jar ? '' : 'selected'}>使用 libraries 参数文件启动（已检测到）</option>`);
  } else if (!preview.jar) {
    jarOptions.push('<option value="" selected>请选择服务端 jar…</option>');
  }
  (preview.jars || []).forEach((j) => {
    jarOptions.push(`<option value="${esc(j)}" ${j === preview.jar ? 'selected' : ''}>${esc(j)}</option>`);
  });
  if (!preview.jars || !preview.jars.length) {
    if (!preview.uses_args) jarOptions.push('<option value="" selected>目录根部没有 jar</option>');
  }
  const warningsHtml = (preview.warnings || []).length
    ? `<div class="muted" style="margin-bottom:10px;line-height:1.7;color:#e0a84a;">${preview.warnings.map((w) => `• ${esc(w)}`).join('<br>')}</div>`
    : '';
  const eulaLine = preview.eula
    ? `<label class="server-eula-line"><input type="checkbox" id="srv-import-eula" checked disabled> 目录里的 eula.txt 已同意 Minecraft EULA</label>`
    : `<label class="server-eula-line"><input type="checkbox" id="srv-import-eula"> 我已阅读并同意 Minecraft EULA（导入时写入该目录的 eula.txt，也可以稍后在“服务器设置”里同意）</label>`;

  const mask = document.createElement('div');
  mask.id = 'server-modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card server-create-card">
      <div class="modal-title">导入已有服务器目录</div>
      <div class="modal-body server-create-body">
        <div class="muted" style="margin-bottom:10px;line-height:1.6;word-break:break-all;">目录：${esc(preview.dir)}<br>不会复制文件、不会覆盖世界与配置；启动、控制台、服务器设置、模组/插件、玩家、备份和全服音乐都会直接作用在这个原目录上。</div>
        ${warningsHtml}
        <div class="server-form-grid">
          <div class="field"><label>服务器名称</label><input id="srv-import-name" maxlength="48" value="${esc(preview.name)}"></div>
          <div class="field"><label>Minecraft 版本</label><input id="srv-import-version" value="${esc(preview.mc_version)}" placeholder="例如 1.20.1"></div>
          <div class="field"><label>服务端类型</label><select id="srv-import-loader">${loaderOptions}</select></div>
          <div class="field"><label>加载器版本（可选）</label><input id="srv-import-loader-version" value="${esc(preview.loader_version)}" placeholder="自动识别"></div>
          <div class="field server-span-2"><label>启动方式 / 服务端 jar</label><select id="srv-import-jar">${jarOptions.join('')}</select></div>
          <div class="field"><label>端口</label><input id="srv-import-port" type="number" min="1" max="65535" value="${esc(preview.port)}"></div>
          <div class="field"><label>正版验证</label><select id="srv-import-online">
            <option value="false" ${preview.online_mode ? '' : 'selected'}>关闭（离线账号也能进）</option>
            <option value="true" ${preview.online_mode ? 'selected' : ''}>开启（仅正版）</option>
          </select></div>
          <div class="field"><label>最大玩家数</label><input id="srv-import-max" type="number" min="1" max="1000" value="${esc(preview.max_players)}"></div>
          <div class="field"><label>最小内存 MB</label><input id="srv-import-min" type="number" min="512" max="65536" value="1024"></div>
          <div class="field"><label>最大内存 MB</label><input id="srv-import-maxmem" type="number" min="512" max="65536" value="4096"></div>
          <div class="field server-span-2"><label>JVM 参数（可选，空格分隔）</label><input id="srv-import-jvm" placeholder="例如 -XX:+UseG1GC"></div>
        </div>
        ${eulaLine}
        <div class="server-create-note muted">${preview.uses_args ? '检测到 Forge / NeoForge 的 libraries 参数文件，启动时会按参数文件拉起服务端；修改内存会自动写入该目录的 user_jvm_args.txt。' : '启动时会使用这里选择的服务端 jar；端口、正版验证等修改会同步到原目录的 server.properties。'}</div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="srv-import-cancel">取消</button>
        <button class="btn" id="srv-import-submit">导入并管理</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const onKey = (e) => { if (e.key === 'Escape') close(); };
  const close = () => {
    document.removeEventListener('keydown', onKey);
    mask.remove();
  };
  document.addEventListener('keydown', onKey);
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  document.getElementById('srv-import-cancel').onclick = close;
  document.getElementById('srv-import-submit').onclick = async () => {
    const name = document.getElementById('srv-import-name').value.trim();
    const mcVersion = document.getElementById('srv-import-version').value.trim();
    const loaderValue = document.getElementById('srv-import-loader').value;
    const jarValue = document.getElementById('srv-import-jar').value.trim();
    if (!name) { toast('请填写服务器名称'); return; }
    if (!mcVersion) { toast('请填写 Minecraft 版本'); return; }
    if (!preview.uses_args && !jarValue) { toast('请选择该目录里的服务端 jar'); return; }
    const eulaBox = document.getElementById('srv-import-eula');
    const eula = !!(eulaBox && (eulaBox.checked || preview.eula));
    const submit = document.getElementById('srv-import-submit');
    submit.disabled = true;
    submit.textContent = '导入中…';
    try {
      const view = await call('import_external_server', {
        options: {
          dir: preview.dir,
          name,
          mc_version: mcVersion,
          loader: loaderValue,
          loader_version: document.getElementById('srv-import-loader-version').value.trim(),
          jar: jarValue,
          port: Number(document.getElementById('srv-import-port').value) || 25565,
          max_players: Number(document.getElementById('srv-import-max').value) || 20,
          online_mode: document.getElementById('srv-import-online').value === 'true',
          min_memory_mb: Number(document.getElementById('srv-import-min').value) || 1024,
          max_memory_mb: Number(document.getElementById('srv-import-maxmem').value) || 4096,
          jvm_args: document.getElementById('srv-import-jvm').value.trim(),
          eula,
        },
      });
      close();
      toast('外部服务器已加入管理列表', 3500);
      state.serverSelected = view.id;
      state.serverTab = 'console';
      state.serverPropsLoaded = false;
      state.serverFilesLoaded = { mods: false, plugins: false };
      state.serverBackupsLoaded = false;
      state.serverPlayersLoaded = false;
      await loadServers(view.id);
    } catch (_) {
      submit.disabled = false;
      submit.textContent = '导入并管理';
    }
  };
}

async function openServerSettings(s) {
  if (document.getElementById('server-modal-mask')) return;
  const mask = document.createElement('div');
  mask.id = 'server-modal-mask';
  mask.className = 'modal-mask';
  mask.innerHTML = `
    <div class="modal-card server-create-card">
      <div class="modal-title">运行设置 · ${esc(s.name)}</div>
      <div class="modal-body">
        <div class="server-form-grid">
          <div class="field"><label>服务器名称</label><input id="srv-set-name" maxlength="48" value="${esc(s.name)}"></div>
          <div class="field"><label>端口</label><input id="srv-set-port" type="number" min="1" max="65535" value="${esc(s.port)}"></div>
          <div class="field"><label>最小内存 MB</label><input id="srv-set-min" type="number" min="512" max="65536" value="${esc(s.min_memory_mb || 1024)}"></div>
          <div class="field"><label>最大内存 MB</label><input id="srv-set-max" type="number" min="512" max="65536" value="${esc(s.max_memory_mb || 4096)}"></div>
          <div class="field"><label>JVM 参数</label><input id="srv-set-jvm" value="${esc(s.jvm_args || '')}" placeholder="留空使用默认"></div>
          <div class="field"><label>实例 Java 路径（留空自动检测）</label><input id="srv-set-java" value="${esc(s.java || '')}" placeholder="例如 /usr/lib/jvm/java-21/bin/java"></div>
        </div>
        <label class="server-eula-line"><input type="checkbox" id="srv-set-auto-restart" ${s.auto_restart !== false ? 'checked' : ''}> 服务器异常退出后自动重启（最多连续 3 次，每次等待 5 秒）</label>
        <div class="muted" style="margin-top:12px;">内存和 JVM 参数在下次启动时生效；端口会同步写入 server.properties。</div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="srv-set-cancel">取消</button>
        <button class="btn" id="srv-set-save">保存</button>
      </div>
    </div>`;
  document.body.appendChild(mask);
  const onKey = (e) => { if (e.key === 'Escape') close(); };
  const close = () => {
    document.removeEventListener('keydown', onKey);
    mask.remove();
  };
  document.addEventListener('keydown', onKey);
  mask.addEventListener('click', (e) => { if (e.target === mask) close(); });
  document.getElementById('srv-set-cancel').onclick = close;
  document.getElementById('srv-set-save').onclick = async () => {
    try {
      const view = await call('update_server', {
        id: s.id,
        settings: {
          name: document.getElementById('srv-set-name').value.trim(),
          port: Number(document.getElementById('srv-set-port').value),
          min_memory_mb: Number(document.getElementById('srv-set-min').value),
          max_memory_mb: Number(document.getElementById('srv-set-max').value),
          jvm_args: document.getElementById('srv-set-jvm').value,
          java: document.getElementById('srv-set-java').value.trim(),
          auto_restart: document.getElementById('srv-set-auto-restart').checked,
        },
      });
      Object.assign(s, view.server || view);
      close();
      toast('运行设置已保存', 3000);
      render();
    } catch (_) { /* call 已提示 */ }
  };
}

/* ---------------- Pro：启动器 / 工作室双模式 ---------------- */
const studioState = {
  seq: 0,
  workers: [
    { id: 'w1', name: '前端工作机', kind: 'ai', platform: 'Doubao · 本地演示', host: '127.0.0.1', state: '在线' },
    { id: 'w2', name: '文档工作机', kind: 'ai', platform: 'Doubao · 本地演示', host: '127.0.0.1', state: '在线' },
    { id: 'w3', name: '局域网真人', kind: 'human', platform: '同一局域网 · 示例', host: '192.168.1.23', state: '空闲' },
  ],
  reviewers: [
    { id: 'r1', name: '审核机 01', kind: 'reviewer', platform: '本地规则 + AI 演示', host: '127.0.0.1', state: '在线' },
  ],
  logs: [
    {
      id: 'sample-1', time: '21:42', text: '启动页布局检查', status: '已完成', statusClass: 'done', filter: 'done',
      sub: '前端工作机 · 检查 1024 / 1240 宽度下的实例列表与左侧栏',
    },
    {
      id: 'sample-2', time: '21:36', text: '下载页版本筛选回归', status: '审核中', statusClass: 'review', filter: 'review',
      sub: '文档工作机 · 等待审核机确认版本筛选结果，未提交代码',
    },
    {
      id: 'sample-3', time: '21:30', text: '工作机 w2 加入工作室', status: '系统', statusClass: '', filter: 'all',
      sub: '来源：本机演示 · 加入前已声明能力：文档、回归检查',
    },
  ],
};

function studioStamp() {
  const d = new Date();
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

function studioKindLabel(kind) {
  return kind === 'human' ? '真人' : kind === 'reviewer' ? '审核' : 'AI';
}

function studioWorkerCard(w, removable = true) {
  const avatarClass = w.kind === 'human' ? 'human' : w.kind === 'reviewer' ? 'reviewer' : '';
  const kind = studioKindLabel(w.kind);
  return `<div class="worker-card" data-studio-worker="${esc(w.id)}">
    <div class="worker-avatar ${avatarClass}">${kind}</div>
    <div class="worker-body">
      <div class="worker-name">${esc(w.name)} <span class="studio-pill" style="padding:1px 5px;font-size:9px">${kind}</span></div>
      <div class="worker-meta">${esc(w.platform || '')}<br>${esc(w.host || '')}</div>
      <div class="worker-state ${w.state === '忙碌' ? 'busy' : ''}">${esc(w.state || '在线')}</div>
    </div>
    ${removable ? `<button class="worker-remove" type="button" title="移除演示节点" data-remove-worker="${esc(w.id)}">×</button>` : ''}
  </div>`;
}

function renderStudio() {
  const shell = document.getElementById('studio-shell');
  if (!shell) return;
  const filter = state.studioFilter || 'all';
  const tab = state.studioTab || 'workers';
  const logs = studioState.logs.filter((l) => filter === 'all' || l.filter === filter);
  const workers = studioState.workers;
  const reviewers = studioState.reviewers;
  const targets = [
    '<option value="auto">自动分配</option>',
    ...reviewers.map((r) => `<option value="${esc(r.id)}">${esc(r.name)}（审核）</option>`),
    ...workers.map((w) => `<option value="${esc(w.id)}">${esc(w.name)}（工作机）</option>`),
  ].join('');

  shell.innerHTML = `
    <aside class="studio-panel studio-left">
      <div class="studio-panel-head">
        <div>
          <div class="studio-title">工作室</div>
          <div class="studio-kicker">LOCAL WORKSPACE · 本地演示</div>
        </div>
        <span class="studio-pill">PRO</span>
      </div>
      <div class="studio-tabs">
        <button class="studio-tab ${tab === 'workers' ? 'active' : ''}" type="button" data-studio-tab="workers">工作机 <b>${workers.length}</b></button>
        <button class="studio-tab ${tab === 'reviewers' ? 'active' : ''}" type="button" data-studio-tab="reviewers">审核机 <b>${reviewers.length}</b></button>
      </div>
      ${tab === 'workers' ? `<div class="studio-section">
        ${workers.map((w) => studioWorkerCard(w)).join('')}
        <button class="studio-add" type="button" id="studio-add-worker">＋ 添加演示工作机</button>
      </div>` : `<div class="studio-section">
        ${reviewers.map((r) => studioWorkerCard(r, false)).join('')}
        <button class="studio-add" type="button" id="studio-add-reviewer">＋ 添加演示审核机</button>
      </div>`}
      <div class="studio-hint">
        这是本地交互原型：节点和任务只写入当前页面，不会连接真实 AI、局域网或执行代码。
        正式版再加入配对、沙箱和审核提交。
      </div>
    </aside>

    <section class="studio-panel studio-main">
      <div class="studio-panel-head">
        <div>
          <div class="studio-title">操作记录</div>
          <div class="studio-kicker">主机视角 · 审核通过后才允许提交</div>
        </div>
        <span class="studio-pill ok">本地演示</span>
      </div>
      <div class="studio-toolbar">
        <button class="studio-filter ${filter === 'all' ? 'active' : ''}" type="button" data-studio-filter="all">全部</button>
        <button class="studio-filter ${filter === 'wait' ? 'active' : ''}" type="button" data-studio-filter="wait">待审核</button>
        <button class="studio-filter ${filter === 'review' ? 'active' : ''}" type="button" data-studio-filter="review">审核中</button>
        <button class="studio-filter ${filter === 'done' ? 'active' : ''}" type="button" data-studio-filter="done">已完成</button>
        <span class="spacer"></span>
        <button class="studio-clear" type="button" id="studio-clear-log">清空演示记录</button>
      </div>
      <div class="studio-log" id="studio-log">
        ${logs.length ? logs.map((l) => `<div class="studio-log-item">
          <div class="studio-log-time">${esc(l.time)}</div>
          <div>
            <div class="studio-log-text">${esc(l.text)}</div>
            ${l.sub ? `<div class="studio-log-sub">${esc(l.sub)}</div>` : ''}
          </div>
          <span class="studio-log-status ${esc(l.statusClass || '')}">${esc(l.status)}</span>
        </div>`).join('') : '<div class="studio-empty">当前筛选下没有记录。<br>在下方发送一个演示任务试试。</div>'}
      </div>
    </section>

    <aside class="studio-panel studio-right">
      <div class="studio-panel-head">
        <div>
          <div class="studio-title">当前拓扑</div>
          <div class="studio-kicker">主机 / 审核机 / 工作机</div>
        </div>
        <span class="studio-pill ok">● 在线</span>
      </div>
      <div class="studio-node host">
        <div class="studio-node-name">当前操作电脑 <span class="studio-pill">主机</span></div>
        <div class="studio-node-meta">本机 · 127.0.0.1 · 负责发送与最终确认</div>
      </div>
      <div class="studio-node-line">↓</div>
      ${reviewers.length ? `<div class="studio-node reviewer">
        <div class="studio-node-name">${esc(reviewers[0].name)} <span class="studio-pill">审核</span></div>
        <div class="studio-node-meta">${esc(reviewers[0].platform || '')}<br>${esc(reviewers[0].host || '')}</div>
      </div>` : ''}
      <div class="studio-node-line">↓</div>
      <div class="studio-worker-grid">
        ${workers.map((w) => `<div class="studio-worker-mini"><b>${esc(w.name)}</b>${esc(w.state || '在线')} · ${esc(w.host || '')}</div>`).join('') || '<div class="studio-empty">还没有工作机</div>'}
      </div>
      <div class="studio-hint">
        红色为主机，蓝色为审核机，青色为工作机。正式版会在连线上显示心跳、任务 ID 和审核结论。
      </div>
    </aside>

    <section class="studio-panel studio-dispatch">
      <div class="studio-dispatch-head">
        <div>
          <div class="studio-title">主机发送台</div>
          <div class="studio-kicker">把需求发给审核机或工作机；提交前需要审核</div>
        </div>
        <span class="studio-pill">DEMO</span>
      </div>
      <div class="studio-dispatch-row">
        <textarea id="studio-input" placeholder="描述一个任务，例如：检查启动页在 1024 宽度下左侧栏和实例列表是否重叠，只输出问题和修改建议。"></textarea>
        <div class="studio-dispatch-side">
          <select class="studio-select" id="studio-target">${targets}</select>
          <label class="studio-check"><input type="checkbox" id="studio-need-review" checked> 提交前需要审核</label>
          <button class="studio-send" type="button" id="studio-send">发送任务</button>
        </div>
      </div>
    </section>`;

  const addWorker = (kind) => {
    const n = kind === 'reviewer' ? studioState.reviewers.length + 1 : studioState.workers.length + 1;
    const item = {
      id: `${kind === 'reviewer' ? 'r' : 'w'}-${Date.now()}`,
      name: `${kind === 'reviewer' ? '审核机' : '工作机'} ${String(n).padStart(2, '0')}`,
      kind,
      platform: kind === 'reviewer' ? '本地规则 + AI 演示' : 'Doubao · 本地演示',
      host: '127.0.0.1',
      state: '在线',
    };
    if (kind === 'reviewer') studioState.reviewers.push(item);
    else studioState.workers.push(item);
    state.studioTab = kind === 'reviewer' ? 'reviewers' : 'workers';
    studioState.logs.unshift({
      id: `log-${Date.now()}`, time: studioStamp(), text: `${item.name} 加入工作室`,
      status: '系统', statusClass: '', filter: 'all', sub: '本地演示节点 · 未建立真实连接',
    });
    renderStudio();
    toast(`${item.name} 已加入（演示）`, 3000);
  };

  const addWorkerBtn = shell.querySelector('#studio-add-worker');
  if (addWorkerBtn) addWorkerBtn.onclick = () => addWorker('worker');
  const addReviewerBtn = shell.querySelector('#studio-add-reviewer');
  if (addReviewerBtn) addReviewerBtn.onclick = () => addWorker('reviewer');
  shell.querySelectorAll('[data-studio-tab]').forEach((btn) => {
    btn.onclick = () => {
      state.studioTab = btn.dataset.studioTab;
      renderStudio();
    };
  });
  shell.querySelectorAll('[data-studio-filter]').forEach((btn) => {
    btn.onclick = () => {
      state.studioFilter = btn.dataset.studioFilter;
      renderStudio();
    };
  });
  shell.querySelector('#studio-clear-log').onclick = () => {
    studioState.logs = [];
    renderStudio();
    toast('演示记录已清空', 2500);
  };
  shell.querySelectorAll('[data-remove-worker]').forEach((btn) => {
    btn.onclick = () => {
      const id = btn.dataset.removeWorker;
      studioState.workers = studioState.workers.filter((w) => w.id !== id);
      studioState.reviewers = studioState.reviewers.filter((r) => r.id !== id);
      renderStudio();
    };
  });
  const send = () => {
    const input = shell.querySelector('#studio-input');
    const text = (input.value || '').trim();
    if (!text) {
      toast('先写一个任务再发送', 3000);
      input.focus();
      return;
    }
    const targetEl = shell.querySelector('#studio-target');
    const targetText = targetEl.options[targetEl.selectedIndex].textContent;
    const needReview = shell.querySelector('#studio-need-review').checked;
    const entry = {
      id: `log-${Date.now()}`,
      time: studioStamp(),
      text,
      status: needReview ? '待审核' : '已发送',
      statusClass: needReview ? 'wait' : '',
      filter: needReview ? 'wait' : 'review',
      sub: `目标：${targetText} · 发起：当前主机 · 本地演示，未真正执行`,
    };
    studioState.logs.unshift(entry);
    input.value = '';
    renderStudio();
    toast('演示任务已发送（不会真的执行）', 3500);
    if (needReview) {
      setTimeout(() => {
        entry.status = '审核中';
        entry.statusClass = 'review';
        entry.filter = 'review';
        entry.sub = `目标：${targetText} · 审核机正在检查 · 本地演示`;
        if (state.appMode === 'studio') renderStudio();
      }, 1200);
      setTimeout(() => {
        entry.status = '演示完成';
        entry.statusClass = 'done';
        entry.filter = 'done';
        entry.sub = `目标：${targetText} · 审核通过后的演示结果 · 未提交代码`;
        if (state.appMode === 'studio') renderStudio();
      }, 3200);
    }
  };
  shell.querySelector('#studio-send').onclick = send;
  shell.querySelector('#studio-input').addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
      e.preventDefault();
      send();
    }
  });
}

function setAppMode(mode) {
  state.appMode = mode;
  document.body.dataset.mode = mode;
  document.querySelectorAll('.mode-btn').forEach((b) => {
    b.classList.toggle('active', b.dataset.mode === mode);
  });
  const launcher = document.getElementById('launcher-shell');
  const studio = document.getElementById('studio-shell');
  if (launcher) launcher.classList.toggle('hidden', mode !== 'launcher');
  if (studio) studio.classList.toggle('hidden', mode !== 'studio');
  if (mode === 'studio') renderStudio();
}

function updateModeVersion() {
  const v = String(state.launcherVersion || '0.15.9').replace(/^v/i, '');
  const title = document.querySelector('.status-bar .app-title');
  if (title) title.textContent = `MC Weather Launcher v${v}`;
  const el = document.getElementById('mode-version');
  if (!el) return;
  el.textContent = `MC Weather Launcher v${v}`;
}

/* ---------------- 音乐播放器 ---------------- */
const musicAudio = new Audio();
musicAudio.preload = 'metadata';

const MUSIC_ICONS = {
  play: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 5v14l11-7z"/></svg>',
  pause: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 5h4v14H6zm8 0h4v14h-4z"/></svg>',
  prev: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6h2v12H6zm3.5 6l8.5 6V6z"/></svg>',
  next: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M16 6h2v12h-2zM6 18l8.5-6L6 6z"/></svg>',
  shuffle: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10.59 9.17L5.41 4 4 5.41l5.17 5.17 1.42-1.41zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4h-5.5zm.33 9.41l-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04-3.13-3.13z"/></svg>',
  repeat: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z"/></svg>',
  repeatOne: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z"/></svg>',
  volume: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z"/></svg>',
  note: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg>',
};

const MUSIC_PLATFORMS = [
  { id: 'netease', name: '网易云音乐' },
  { id: 'kuwo', name: '酷我音乐' },
  { id: 'kugou', name: '酷狗音乐' },
];
// 打开音乐页 / 切换平台时自动搜索的关键词：三平台都能按它返回热门歌曲。
const MUSIC_HOT_QUERY = '热门歌曲';

// 音乐列表封面：按需懒加载 + 缓存，避免一次为几千首歌解包封面。
// 缓存值为 data URL 或空字符串（表示这首歌没有内嵌封面）。
const MUSIC_COVER_LIMIT = 120;
const musicCoverCache = new Map();
const musicCoverPending = new Set();
const musicCoverQueue = [];
let musicCoverActive = 0;
let musicCoverObserver = null;

function musicCoverNoteHtml() {
  return `<span class="music-track-note">${MUSIC_ICONS.note}</span>`;
}

function rememberMusicCover(path, url) {
  if (!path) return;
  if (musicCoverCache.has(path)) musicCoverCache.delete(path);
  musicCoverCache.set(path, url || '');
  while (musicCoverCache.size > MUSIC_COVER_LIMIT) {
    const oldest = musicCoverCache.keys().next().value;
    if (oldest === path) break;
    musicCoverCache.delete(oldest);
  }
}

function paintMusicCoverPath(path) {
  const url = musicCoverCache.get(path) || '';
  document.querySelectorAll('.music-track-cover').forEach((box) => {
    if (box.dataset.coverPath !== path) return;
    const slot = box.querySelector('.music-cover-slot');
    if (slot) slot.innerHTML = url ? `<img src="${esc(url)}" alt="" loading="lazy" />` : musicCoverNoteHtml();
  });
}

function pumpMusicCoverQueue() {
  while (musicCoverActive < 3 && musicCoverQueue.length) {
    const path = musicCoverQueue.shift();
    if (!path) continue;
    if (musicCoverCache.has(path)) {
      musicCoverPending.delete(path);
      continue;
    }
    musicCoverActive += 1;
    invoke('music_cover', { path })
      .then((url) => {
        rememberMusicCover(path, url || '');
        paintMusicCoverPath(path);
      })
      .catch(() => {
        rememberMusicCover(path, '');
        paintMusicCoverPath(path);
      })
      .finally(() => {
        musicCoverPending.delete(path);
        musicCoverActive -= 1;
        pumpMusicCoverQueue();
      });
  }
}

function enqueueMusicCover(path) {
  if (!path || musicCoverCache.has(path) || musicCoverPending.has(path)) return;
  if (musicCoverQueue.includes(path)) return;
  musicCoverPending.add(path);
  musicCoverQueue.push(path);
  pumpMusicCoverQueue();
}

function setupMusicListCovers(list) {
  if (musicCoverObserver) {
    musicCoverObserver.disconnect();
    musicCoverObserver = null;
  }
  if (!list) return;
  const boxes = Array.from(list.querySelectorAll('.music-track-cover[data-cover-path]'));
  if (!boxes.length) return;
  // 已经缓存过的直接画好，不用再观察。
  boxes.forEach((box) => {
    const path = box.dataset.coverPath;
    if (!path || !musicCoverCache.has(path)) return;
    const url = musicCoverCache.get(path);
    const slot = box.querySelector('.music-cover-slot');
    if (slot && url) slot.innerHTML = `<img src="${esc(url)}" alt="" loading="lazy" />`;
  });
  if (typeof IntersectionObserver === 'undefined') {
    boxes.slice(0, 32).forEach((box) => enqueueMusicCover(box.dataset.coverPath));
    return;
  }
  musicCoverObserver = new IntersectionObserver((entries) => {
    entries.forEach((entry) => {
      if (!entry.isIntersecting) return;
      const path = entry.target.dataset.coverPath;
      if (musicCoverObserver) musicCoverObserver.unobserve(entry.target);
      enqueueMusicCover(path);
    });
  }, { root: list, rootMargin: '160px 0px' });
  boxes.forEach((box) => {
    const path = box.dataset.coverPath;
    if (!path || musicCoverCache.has(path)) return;
    musicCoverObserver.observe(box);
  });
}

function loadMusicVolume() {
  const raw = Number(localStorage.getItem('mcw.music.volume'));
  if (!Number.isFinite(raw)) return 80;
  return Math.max(0, Math.min(100, Math.round(raw)));
}

function musicFmtClock(sec) {
  const total = Math.max(0, Math.floor(Number(sec) || 0));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, '0');
  const ss = String(s).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function musicFmtTrackDuration(ms) {
  const sec = Math.floor((Number(ms) || 0) / 1000);
  return sec > 0 ? musicFmtClock(sec) : '--:--';
}

function musicFileUrl(path) {
  const track = state.music.tracks.find((t) => t.path === path);
  if (track && track.url) return track.url;
  try {
    const convert = tauriCore.convertFileSrc
      || (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.convertFileSrc);
    if (typeof convert === 'function') return convert(path);
  } catch (_) { /* 回落原路径 */ }
  return path;
}

function musicOnlineAsTrack(song) {
  if (!song) return null;
  const title = song.title || '未知歌曲';
  const artist = song.artist || '';
  return {
    path: `online:${song.platform}:${song.id}`,
    fileName: [artist, title].filter(Boolean).join(' - '),
    title,
    artist,
    album: song.album || '',
    durationMs: Number(song.durationMs) || 0,
    hasLyrics: false,
    lyricsSource: 'online',
    ext: 'mp3',
    online: true,
    platform: song.platform,
    id: song.id,
    cover: song.cover || '',
  };
}

function musicCurrentTrack() {
  const m = state.music;
  if (m.currentPath) return m.tracks.find((t) => t.path === m.currentPath) || null;
  if (m.onlineCurrent) return musicOnlineAsTrack(m.onlineCurrent);
  return null;
}

function musicIsOnlineTrack() {
  const m = state.music;
  return !m.currentPath && !!m.onlineCurrent;
}

function musicFilteredTracks() {
  const m = state.music;
  const q = String(m.query || '').trim().toLowerCase();
  if (!q) return m.tracks;
  return m.tracks.filter((t) =>
    `${t.title} ${t.artist} ${t.album} ${t.fileName}`.toLowerCase().includes(q)
  );
}

function musicTrackSub(track) {
  if (!track) return '';
  const parts = [];
  if (track.artist) parts.push(track.artist);
  if (track.album) parts.push(track.album);
  if (!parts.length) parts.push(track.fileName);
  return parts.join(' · ');
}

function musicRepeatTitle() {
  const r = state.music.repeat;
  if (r === 'one') return '单曲循环';
  if (r === 'off') return '顺序播放（播完停止）';
  return '列表循环';
}

function musicPlaybackErrorText(track) {
  if (track && track.online) {
    return '在线播放失败：当前音频流可能受版权 / 会员限制或平台暂时不可用，可以换其他平台搜索，或点「下载」后再试';
  }
  const ext = track && track.ext ? String(track.ext).toUpperCase() : '';
  return `无法播放${ext ? ` ${ext} ` : ''}文件：当前系统的媒体组件可能不支持该格式，建议转换为 MP3 / FLAC，或安装对应的音频解码组件`;
}

function musicSeekTo(sec) {
  const m = state.music;
  const max = Number.isFinite(musicAudio.duration) && musicAudio.duration > 0
    ? musicAudio.duration : (m.duration || 0);
  if (!(max > 0)) return;
  const target = Math.max(0, Math.min(max, Number(sec) || 0));
  try { musicAudio.currentTime = target; } catch (_) { /* 音频尚未就绪 */ }
  m.currentTime = target;
  if (state.view === 'music') {
    syncMusicProgressUi();
    syncMusicLyricsUi(true);
  }
}

function setupMusicAudio() {
  musicAudio.volume = state.music.volume / 100;
  musicAudio.addEventListener('play', () => {
    state.music.playing = true;
    state.music.error = '';
    updateMusicPlayStateUi();
    if (state.view === 'music') updateMusicCover();
  });
  musicAudio.addEventListener('pause', () => {
    if (musicAudio.ended) return;
    state.music.playing = false;
    updateMusicPlayStateUi();
  });
  musicAudio.addEventListener('timeupdate', () => {
    const m = state.music;
    m.currentTime = musicAudio.currentTime || 0;
    if (Number.isFinite(musicAudio.duration) && musicAudio.duration > 0) {
      m.duration = musicAudio.duration;
    }
    if (state.view === 'music') {
      syncMusicProgressUi();
      syncMusicLyricsUi();
    } else {
      const fill = document.getElementById('music-mini-fill');
      if (fill && m.duration > 0) {
        fill.style.width = `${Math.max(0, Math.min(100, (m.currentTime / m.duration) * 100)).toFixed(1)}%`;
      }
    }
  });
  const onDuration = () => {
    const m = state.music;
    if (Number.isFinite(musicAudio.duration) && musicAudio.duration > 0) {
      m.duration = musicAudio.duration;
      if (state.view === 'music') syncMusicProgressUi();
    }
  };
  musicAudio.addEventListener('loadedmetadata', onDuration);
  musicAudio.addEventListener('durationchange', onDuration);
  musicAudio.addEventListener('ended', () => {
    const m = state.music;
    if (m.repeat === 'one') {
      musicAudio.currentTime = 0;
      musicAudio.play().catch((err) => handleMusicAudioError(err));
      return;
    }
    if (musicIsOnlineTrack()) {
      // 在线单曲播完后按在线结果列表自动续播；没有下一首就停在当前歌。
      musicNext(true);
      return;
    }
    musicNext(true);
  });
  musicAudio.addEventListener('error', () => {
    if (!state.music.currentPath) return;
    handleMusicAudioError(null);
  });
  musicAudio.addEventListener('volumechange', () => {
    const m = state.music;
    const vol = document.getElementById('music-volume');
    const pct = Math.round((musicAudio.volume || 0) * 100);
    if (vol && document.activeElement !== vol && Math.abs(pct - m.volume) > 1) {
      m.volume = pct;
      vol.value = String(pct);
    }
  });
}

function handleMusicAudioError(err) {
  const m = state.music;
  if (err && err.name === 'AbortError') return;
  const code = musicAudio.error && musicAudio.error.code;
  if (code === 1) return; // MEDIA_ERR_ABORTED（切歌导致）
  m.playing = false;
  m.error = musicPlaybackErrorText(musicCurrentTrack());
  updateMusicPlayStateUi();
  if (state.view === 'music') updateMusicCover();
  const now = Date.now();
  if (now - m.lastErrorToast > 3000) {
    m.lastErrorToast = now;
    toast(m.error, 8000);
  }
}

async function loadMusicLibrary(force = false) {
  const m = state.music;
  if (m.loading) return;
  if (m.ready && !force) return;
  m.loading = true;
  m.error = '';
  if (state.view === 'music') render();
  try {
    const dir = ((state.config && state.config.music_dir) || '').trim();
    const [def, lib] = await Promise.all([
      call('music_default_dir').catch(() => ({ dir: '', exists: false })),
      call('music_scan', { dir: dir || null }),
    ]);
    m.defaultDir = def.dir || '';
    m.library = lib;
    m.tracks = Array.isArray(lib.tracks) ? lib.tracks : [];
    m.ready = true;
    const idx = m.currentPath ? m.tracks.findIndex((t) => t.path === m.currentPath) : -1;
    m.currentIndex = idx;
    if (!m.currentPath) {
      const last = localStorage.getItem('mcw.music.last') || '';
      if (last && m.tracks.some((t) => t.path === last)) m.pendingRestore = last;
    }
  } catch (err) {
    m.error = typeof err === 'string' ? err : (err && err.message) || '读取音乐文件夹失败';
  } finally {
    m.loading = false;
  }
  if (state.view === 'music') render();
  renderMusicMini();
  if (m.pendingRestore) {
    const path = m.pendingRestore;
    m.pendingRestore = '';
    if (state.view === 'music') loadMusicTrack(path, { play: false });
  }
}

async function setMusicFolder(dir) {
  const m = state.music;
  const next = { ...(state.config || {}), music_dir: (dir || '').trim() };
  try {
    await call('save_config', { config: next });
    state.config = next;
    stopMusic();
    m.ready = false;
    m.query = '';
    await loadMusicLibrary(true);
    toast(dir ? '已切换音乐文件夹' : '已恢复读取系统音乐文件夹', 3500);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '切换音乐文件夹失败';
    toast(msg, 6000);
  }
}

async function pickMusicFolder() {
  try {
    const picked = await invoke('plugin:dialog|open', {
      options: {
        directory: true,
        multiple: false,
        title: '选择音乐文件夹',
        defaultPath: (state.music.library && state.music.library.dir) || state.music.defaultDir || undefined,
      },
    });
    const dir = normalizeDialogPaths(picked)[0];
    if (dir) await setMusicFolder(dir);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '无法打开文件夹选择器';
    toast(msg, 6000);
  }
}

function renderMusic(view) {
  const m = state.music;
  if (!m.ready && !m.loading && !m.error) {
    setTimeout(() => loadMusicLibrary(), 0);
  }
  if (m.loading && !m.ready) {
    view.innerHTML = '<div class="card"><div class="loading-text">正在读取音乐文件夹…</div><div class="loading-bar"></div></div>';
    return;
  }
  if (m.error && !m.ready) {
    view.innerHTML = `<div class="card"><h3>音乐库读取失败</h3><div class="dim" style="margin-top:8px;">${esc(m.error)}</div><button class="btn secondary" id="music-retry" type="button" style="width:auto;margin-top:12px;">重试</button></div>`;
    const retry = document.getElementById('music-retry');
    if (retry) retry.onclick = () => { m.error = ''; m.ready = false; render(); };
    return;
  }
  const lib = m.library || { dir: '', isDefault: true, exists: false, tracks: [], truncated: false };
  const track = musicCurrentTrack();
  const hasTrack = !!track;
  const isOnline = !!m.onlineMode;
  const canPlay = hasTrack || (isOnline && m.onlineResults.length > 0);
  const nowSub = hasTrack
    ? (track.online ? `在线播放 · ${musicTrackSub(track)}` : musicTrackSub(track))
    : (isOnline ? '点搜索结果右侧「播放」即可在线听，无需下载' : '从左侧列表选一首歌开始播放');
  view.innerHTML = `
    <div class="music-layout">
      <aside class="card music-library">
        <div class="music-mode-tabs" role="tablist" aria-label="音乐来源">
          <button type="button" class="music-mode-tab ${isOnline ? '' : 'active'}" data-music-mode="local">本地音乐</button>
          <button type="button" class="music-mode-tab ${isOnline ? 'active' : ''}" data-music-mode="online">在线搜歌</button>
        </div>
        ${isOnline ? `
        <div class="music-lib-head">
          <div style="min-width:0;">
            <h3>在线搜歌</h3>
            <div class="music-lib-path" title="${esc(lib.dir || '')}">下载到：${esc(lib.dir || '读取音乐文件夹中…')}</div>
          </div>
          <div class="music-lib-actions">
            <button class="btn secondary" id="music-pick-folder" type="button">选择文件夹</button>
          </div>
        </div>
        <div id="music-account-bar" class="music-account-bar"></div>
        <div class="music-online-form">
          <select id="music-platform" class="music-platform-select" title="选择搜索与下载平台">
            ${MUSIC_PLATFORMS.map((p) => `<option value="${p.id}" ${m.platform === p.id ? 'selected' : ''}>${p.name}</option>`).join('')}
          </select>
          <div class="music-online-row">
            <input id="music-online-input" class="music-search" type="search" placeholder="输入歌名、歌手或专辑…" value="${esc(m.onlineQuery)}" autocomplete="off" />
            <button class="btn music-online-go" id="music-online-go" type="button">搜索</button>
          </div>
        </div>
        <div id="music-online-list" class="music-track-list music-online-list"></div>
        <div class="music-lib-foot">支持网易云音乐 / 酷我音乐 / 酷狗音乐。点「播放」可直接在线听（不写入本地），点「下载」才会保存到当前音乐文件夹并匹配歌词；登录网易云账号后可播放会员歌曲。遇到付费或版权受限的歌曲时，换一个平台再试即可。</div>
        ` : `
        <div class="music-lib-head">
          <div style="min-width:0;">
            <h3>音乐库</h3>
            <div class="music-lib-path" title="${esc(lib.dir || '')}">${esc(lib.dir || '读取系统音乐文件夹…')}</div>
          </div>
          <div class="music-lib-actions">
            <button class="btn secondary" id="music-pick-folder" type="button">选择文件夹</button>
            <button class="btn secondary" id="music-rescan" type="button">重新扫描</button>
          </div>
        </div>
        <div class="music-lib-badges">
          <span class="music-badge">${lib.isDefault ? '系统音乐文件夹' : '自定义文件夹'}</span>
          <span class="music-badge dim-badge">${m.tracks.length} 首</span>
          ${!lib.isDefault ? '<button class="music-link" id="music-use-default" type="button">恢复系统音乐文件夹</button>' : ''}
          ${lib.truncated ? '<span class="music-badge dim-badge">仅显示前 3000 首</span>' : ''}
        </div>
        <input id="music-search" class="music-search" type="search" placeholder="搜索歌曲、歌手或专辑…" value="${esc(m.query)}" autocomplete="off" />
        <div id="music-track-list" class="music-track-list"></div>
        <div class="music-lib-foot">支持 mp3 / flac / wav / ogg / m4a / aac / opus。歌词优先读取歌曲同目录的同名 .lrc 文件和内嵌歌词，本地没有时自动联网匹配在线歌词。</div>
        `}
      </aside>
      <section class="music-stage">
        <div class="card music-now" id="music-now">
          <div class="music-cover ${m.playing ? 'playing' : ''}" id="music-cover"></div>
          <div class="music-now-info">
            <div class="music-now-kicker">正在播放</div>
            <div class="music-now-title" id="music-now-title">${hasTrack ? esc(track.title) : '还没有选择歌曲'}</div>
            <div class="music-now-sub" id="music-now-sub">${esc(nowSub)}</div>
            <div class="music-controls">
              <button class="music-ctrl" id="music-shuffle" type="button" title="随机播放">${MUSIC_ICONS.shuffle}</button>
              <button class="music-ctrl" id="music-prev" type="button" title="上一首" ${hasTrack ? '' : 'disabled'}>${MUSIC_ICONS.prev}</button>
              <button class="music-ctrl main" id="music-play" type="button" title="播放/暂停" ${canPlay ? '' : 'disabled'}>${m.playing ? MUSIC_ICONS.pause : MUSIC_ICONS.play}</button>
              <button class="music-ctrl" id="music-next" type="button" title="下一首" ${(m.tracks.length || (isOnline && m.onlineResults.length > 0)) ? '' : 'disabled'}>${MUSIC_ICONS.next}</button>
              <button class="music-ctrl" id="music-repeat" type="button">${m.repeat === 'one' ? MUSIC_ICONS.repeatOne : MUSIC_ICONS.repeat}</button>
            </div>
            <div class="music-progress-row">
              <span class="music-time" id="music-cur">${musicFmtClock(m.currentTime)}</span>
              <input type="range" id="music-seek" min="0" max="1000" step="1" value="${m.duration > 0 ? Math.round((m.currentTime / m.duration) * 1000) : 0}" ${hasTrack ? '' : 'disabled'} />
              <span class="music-time" id="music-dur">${musicFmtClock(m.duration)}</span>
              <span class="music-volume">${MUSIC_ICONS.volume}<input type="range" id="music-volume" min="0" max="100" step="1" value="${m.volume}" title="音量 ${m.volume}%" /></span>
            </div>
            <div class="music-error" id="music-error" style="${m.error ? '' : 'display:none;'}">${esc(m.error || '')}</div>
          </div>
        </div>
        <div class="card music-lyrics-card">
          <div class="music-lyrics-head">
            <span>歌词</span>
            <span class="music-badge dim-badge" id="music-lyrics-src">—</span>
          </div>
          <div class="music-lyrics" id="music-lyrics"></div>
        </div>
      </section>
    </div>`;

  const bindClick = (id, fn) => {
    const el = document.getElementById(id);
    if (el) el.onclick = fn;
  };
  bindClick('music-pick-folder', () => pickMusicFolder());
  bindClick('music-rescan', () => { m.ready = false; loadMusicLibrary(true); });
  bindClick('music-use-default', () => setMusicFolder(''));
  bindClick('music-shuffle', () => { m.shuffle = !m.shuffle; updateMusicControlButtons(); });
  bindClick('music-prev', () => musicPrev());
  bindClick('music-play', () => musicToggle());
  bindClick('music-next', () => musicNext(false));
  bindClick('music-repeat', () => {
    m.repeat = m.repeat === 'all' ? 'one' : m.repeat === 'one' ? 'off' : 'all';
    updateMusicControlButtons();
    toast(`播放模式：${musicRepeatTitle()}`, 2200);
  });
  view.querySelectorAll('[data-music-mode]').forEach((tab) => {
    tab.onclick = () => {
      const nextOnline = tab.dataset.musicMode === 'online';
      if (m.onlineMode === nextOnline) return;
      m.onlineMode = nextOnline;
      render();
      if (nextOnline) setTimeout(() => document.getElementById('music-online-input')?.focus(), 0);
    };
  });
  const platformSel = document.getElementById('music-platform');
  if (platformSel) {
    platformSel.onchange = () => {
      m.platform = platformSel.value;
      try { localStorage.setItem('mcw.music.platform', m.platform); } catch (_) { /* 忽略 */ }
      const q = String(m.onlineQuery || '').trim();
      // 还没输入关键词，或者当前就在看“热门歌曲”时，换源自动加载新平台的热门歌曲；
      // 正在搜索某首具体的歌时，换源继续在新平台搜索这首歌。
      if (!q || q === MUSIC_HOT_QUERY) {
        autoSearchHotSongs();
      } else {
        searchOnlineMusic({ force: true });
      }
    };
  }
  const onlineInput = document.getElementById('music-online-input');
  if (onlineInput) {
    onlineInput.oninput = () => {
      m.onlineQuery = onlineInput.value;
      if (!m.onlineQuery.trim() && (m.onlineSearched || m.onlineError)) {
        m.onlineSearched = false;
        m.onlineError = '';
        m.onlineResults = [];
        m.hotPlatform = '';
        renderMusicOnlineListDom();
      }
    };
    onlineInput.onkeydown = (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        m.onlineQuery = onlineInput.value;
        searchOnlineMusic();
      }
    };
  }
  bindClick('music-online-go', () => {
    const input = document.getElementById('music-online-input');
    if (input) m.onlineQuery = input.value;
    searchOnlineMusic();
  });
  const search = document.getElementById('music-search');
  if (search) search.oninput = () => { m.query = search.value; renderMusicTrackListDom(); };
  const seek = document.getElementById('music-seek');
  if (seek) {
    seek.oninput = () => {
      const label = document.getElementById('music-cur');
      if (label) label.textContent = musicFmtClock((Number(seek.value) / 1000) * (m.duration || 0));
    };
    seek.onchange = () => {
      m.seeking = false;
      if (!m.duration) return;
      musicSeekTo((Number(seek.value) / 1000) * m.duration);
    };
    seek.onpointerdown = () => { m.seeking = true; };
    seek.onpointerup = () => { m.seeking = false; };
  }
  const vol = document.getElementById('music-volume');
  if (vol) {
    vol.oninput = () => {
      m.volume = Math.max(0, Math.min(100, Number(vol.value) || 0));
      musicAudio.volume = m.volume / 100;
      vol.title = `音量 ${m.volume}%`;
      try { localStorage.setItem('mcw.music.volume', String(m.volume)); } catch (_) { /* 忽略 */ }
    };
  }
  const list = document.getElementById('music-track-list');
  if (list) {
    list.onclick = (e) => {
      const row = e.target.closest('[data-music-path]');
      if (!row) return;
      const path = row.dataset.musicPath;
      if (m.currentPath === path) { musicToggle(); return; }
      loadMusicTrack(path, { play: true });
    };
  }
  const lyrics = document.getElementById('music-lyrics');
  if (lyrics) {
    lyrics.onclick = (e) => {
      const line = e.target.closest('[data-lyric-time]');
      if (!line) return;
      const ms = Number(line.dataset.lyricTime);
      if (!Number.isFinite(ms)) return;
      musicSeekTo(ms / 1000);
    };
  }

  if (isOnline) {
    renderMusicOnlineListDom();
    // 第一次打开音乐页（或当前平台还没加载过内容）时自动搜索当前平台的热门歌曲。
    if (!m.onlineSearched && !m.onlineLoading && !m.onlineError && m.hotPlatform !== m.platform) {
      setTimeout(() => autoSearchHotSongs(), 0);
    }
  } else {
    renderMusicTrackListDom();
  }
  renderMusicAccountBar();
  if (isOnline) loadMusicAccount();
  updateMusicCover();
  updateMusicControlButtons();
  renderMusicLyricsDom();
  syncMusicProgressUi();
  syncMusicLyricsUi(true);
}

function renderMusicOnlineButton() {
  const m = state.music;
  const btn = document.getElementById('music-online-go');
  if (!btn) return;
  btn.disabled = !!m.onlineLoading;
  btn.textContent = m.onlineLoading ? '搜索中…' : '搜索';
}

let musicQrPollTimer = null;

function renderMusicOnlineListDom() {
  const list = document.getElementById('music-online-list');
  if (!list) return;
  const m = state.music;
  const scrollTop = list.scrollTop;
  renderMusicOnlineButton();
  if (m.onlineLoading) {
    list.innerHTML = '<div class="music-empty">正在搜索，请稍候…</div>';
    return;
  }
  if (m.onlineError) {
    list.innerHTML = `<div class="music-empty">搜索失败：${esc(m.onlineError)}<br>请检查网络后重试，或换一个平台。</div>`;
    return;
  }
  if (!m.onlineSearched) {
    list.innerHTML = '<div class="music-empty">正在加载当前平台的热门歌曲，也可以输入歌名 / 歌手 / 专辑搜索。<br>点「播放」可直接在线听，无需下载；点「下载」才会保存到本地音乐文件夹。</div>';
    return;
  }
  if (!m.onlineResults.length) {
    list.innerHTML = `<div class="music-empty">没有搜索到「${esc(String(m.onlineQuery || '').trim())}」<br>换个关键词、歌手名，或者换一个平台试试。</div>`;
    return;
  }
  const platformName = (id) => (MUSIC_PLATFORMS.find((p) => p.id === id) || {}).name || id;
  const noticeHtml = m.onlineNotice
    ? `<div class="music-online-notice">${esc(m.onlineNotice)}</div>`
    : '';
  list.innerHTML = noticeHtml + m.onlineResults.map((s, i) => {
    const key = `${s.platform}:${s.id}`;
    const busy = !!m.onlineDownloading[key];
    const active = !m.currentPath && !!m.onlineCurrent
      && m.onlineCurrent.platform === s.platform && m.onlineCurrent.id === s.id;
    const sub = [s.artist, s.album].filter(Boolean).join(' · ') || '—';
    const playLabel = active ? (m.playing ? '暂停' : '继续') : '播放';
    return `<div class="music-online-item ${active ? 'active' : ''}">
      <div class="music-online-cover">${s.cover ? `<img src="${esc(s.cover)}" alt="" loading="lazy" />` : musicCoverNoteHtml()}</div>
      <div class="music-online-info">
        <div class="music-track-title" title="${esc(s.title)}">${active ? '<span class="music-eq"><i></i><i></i><i></i></span>' : ''}${esc(s.title)}</div>
        <div class="music-track-sub" title="${esc(sub)}">${esc(sub)}</div>
      </div>
      <div class="music-online-side">
        <span class="music-badge dim-badge">${esc(platformName(s.platform))}</span>
        <span class="music-track-dur">${musicFmtTrackDuration(s.durationMs)}</span>
        <button class="btn btn-sm music-online-play ${active ? 'active' : ''}" type="button" data-online-play="${i}">${playLabel}</button>
        <button class="btn btn-sm secondary music-online-dl" type="button" data-online-download="${i}" ${busy ? 'disabled' : ''}>${busy ? '下载中…' : '下载'}</button>
      </div>
    </div>`;
  }).join('');
  list.querySelectorAll('[data-online-play]').forEach((btn) => {
    btn.onclick = () => {
      const idx = Number(btn.dataset.onlinePlay);
      const song = m.onlineResults[idx];
      if (song) playOnlineSong(song);
    };
  });
  list.querySelectorAll('[data-online-download]').forEach((btn) => {
    btn.onclick = () => {
      const idx = Number(btn.dataset.onlineDownload);
      const song = m.onlineResults[idx];
      if (song) downloadOnlineSong(song);
    };
  });
  // 封面加载失败（防盗链/CDN 异常）时回退成音符图标，不显示裂图。
  list.querySelectorAll('.music-online-cover img').forEach((img) => {
    img.onerror = () => {
      const box = img.parentElement;
      if (box) box.innerHTML = musicCoverNoteHtml();
    };
  });
  list.scrollTop = scrollTop;
}

/* ---------------- 音乐账号（网易云扫码登录） ---------------- */
function closeMusicLogin() {
  if (musicQrPollTimer) {
    clearTimeout(musicQrPollTimer);
    musicQrPollTimer = null;
  }
  const el = document.getElementById('music-login-modal');
  if (el) el.remove();
}

async function logoutMusicAccount() {
  const ok = await askConfirm('退出音乐账号？', '退出后会清除本机保存的网易云登录状态，在线播放将恢复为未登录状态。', '退出');
  if (!ok) return;
  try {
    await call('music_account_logout');
    state.music.account = { loggedIn: false, platform: 'netease', userId: 0, nickname: '', avatarUrl: '', vipType: 0 };
    renderMusicAccountBar();
    if (state.view === 'music' && state.music.onlineMode) renderMusicOnlineListDom();
    toast('已退出音乐账号', 2800);
  } catch (_) { /* call 已提示 */ }
}

function renderMusicAccountBar() {
  const box = document.getElementById('music-account-bar');
  if (!box) return;
  const acc = state.music.account;
  if (!acc || !acc.loggedIn) {
    box.innerHTML = `
      <span class="music-account-hint">未登录音乐账号</span>
      <button class="btn secondary btn-sm" id="music-account-login" type="button">扫码登录网易云</button>`;
    const btn = document.getElementById('music-account-login');
    if (btn) btn.onclick = () => openMusicLogin();
    return;
  }
  const avatar = acc.avatarUrl
    ? `<img src="${esc(acc.avatarUrl)}" alt="" />`
    : '<span>♪</span>';
  const vip = Number(acc.vipType) > 0 ? '<span class="music-badge">VIP</span>' : '';
  box.innerHTML = `
    <div class="music-account-user">
      <span class="music-account-avatar">${avatar}</span>
      <span class="music-account-meta">
        <span class="music-account-name">${esc(acc.nickname || '网易云用户')}${vip}</span>
        <span class="music-account-sub">网易云音乐已登录</span>
      </span>
    </div>
    <button class="btn secondary btn-sm" id="music-account-logout" type="button">退出</button>`;
  const out = document.getElementById('music-account-logout');
  if (out) out.onclick = () => logoutMusicAccount();
}

async function loadMusicAccount(force = false) {
  const m = state.music;
  if (m.accountLoading) return;
  if (m.account && !force) return;
  m.accountLoading = true;
  try {
    const status = await call('music_account_status');
    if (status && typeof status === 'object') m.account = status;
  } catch (_) {
    if (!m.account) m.account = { loggedIn: false, platform: 'netease', userId: 0, nickname: '', avatarUrl: '', vipType: 0 };
  } finally {
    m.accountLoading = false;
  }
  renderMusicAccountBar();
}

async function startMusicQr() {
  if (musicQrPollTimer) {
    clearTimeout(musicQrPollTimer);
    musicQrPollTimer = null;
  }
  const box = document.getElementById('music-qr-box');
  const status = document.getElementById('music-qr-status');
  if (!box) return;
  box.classList.remove('expired');
  box.innerHTML = '<div class="loading-text">正在生成二维码…</div>';
  if (status) status.textContent = '正在向网易云请求二维码…';
  let res;
  try {
    res = await call('music_account_qr_start');
  } catch (err) {
    if (!document.getElementById('music-login-modal')) return;
    box.innerHTML = '<div class="music-empty">生成二维码失败，请检查网络后点「刷新二维码」。</div>';
    if (status) status.textContent = (typeof err === 'string' ? err : (err && err.message) || '生成二维码失败');
    return;
  }
  if (!document.getElementById('music-login-modal')) return;
  const qrUrl = res.qrDataUrl || '';
  if (!qrUrl || !res.key) {
    box.innerHTML = '<div class="music-empty">网易云没有返回二维码，请点「刷新二维码」重试。</div>';
    return;
  }
  box.innerHTML = `<img src="${esc(qrUrl)}" alt="网易云音乐登录二维码" />`;
  if (status) status.textContent = '请使用网易云音乐 App 扫码登录';
  const key = res.key;
  const poll = async () => {
    if (!document.getElementById('music-login-modal')) return;
    try {
      const r = await call('music_account_qr_poll', { key });
      if (!document.getElementById('music-login-modal')) return;
      const st = r && r.status ? r.status : 'error';
      if (status) status.textContent = (r && r.message) || '';
      if (st === 'confirmed') {
        state.music.account = r.account || { loggedIn: true, platform: 'netease', nickname: '网易云用户' };
        renderMusicAccountBar();
        closeMusicLogin();
        toast(`已登录网易云音乐${r.account && r.account.nickname ? '：' + r.account.nickname : ''}`, 4200);
        if (state.view === 'music' && state.music.onlineMode) renderMusicOnlineListDom();
        return;
      }
      if (st === 'expired' || st === 'error') {
        box.classList.add('expired');
        return;
      }
      musicQrPollTimer = setTimeout(poll, st === 'scanned' ? 1200 : 2200);
    } catch (err) {
      if (!document.getElementById('music-login-modal')) return;
      if (status) status.textContent = (typeof err === 'string' ? err : '查询扫码状态失败，正在重试…');
      musicQrPollTimer = setTimeout(poll, 3500);
    }
  };
  musicQrPollTimer = setTimeout(poll, 1500);
}

function openMusicLogin() {
  closeMusicLogin();
  const overlay = document.createElement('div');
  overlay.id = 'music-login-modal';
  overlay.className = 'modal-mask';
  overlay.innerHTML = `
    <div class="modal-card music-login-card" style="width:min(420px,92vw);">
      <div class="modal-title">登录网易云音乐</div>
      <div class="modal-body">
        <div class="music-qr-box" id="music-qr-box"><div class="loading-text">正在生成二维码…</div></div>
        <div class="music-qr-status" id="music-qr-status">请使用网易云音乐 App 扫码登录</div>
        <div class="dim" style="font-size:12px;line-height:1.7;">打开网易云音乐 App → 右上角「扫一扫」→ 扫描二维码并在手机上确认。登录状态只加密保存在本机，用于在线播放会员歌曲和更高音质。</div>
      </div>
      <div class="modal-actions">
        <button class="btn secondary" id="music-login-refresh" type="button">刷新二维码</button>
        <button class="btn secondary" id="music-login-close" type="button">关闭</button>
      </div>
    </div>`;
  document.body.appendChild(overlay);
  overlay.addEventListener('click', (e) => { if (e.target === overlay) closeMusicLogin(); });
  const closeBtn = document.getElementById('music-login-close');
  if (closeBtn) closeBtn.onclick = () => closeMusicLogin();
  const refreshBtn = document.getElementById('music-login-refresh');
  if (refreshBtn) refreshBtn.onclick = () => startMusicQr();
  startMusicQr();
}

// 自动加载热门歌曲：把搜索框填成“热门歌曲”并发起搜索。
// 不依赖输入框焦点，打开音乐页和切换平台都可以直接调用。
async function autoSearchHotSongs() {
  const m = state.music;
  if (!m.onlineMode) return;
  // 同一平台的同一轮热门加载已经在进行时，避免重复触发（例如页面重复 render）。
  if (m.onlineLoading && m.hotPlatform === m.platform
    && String(m.onlineQuery || '').trim() === MUSIC_HOT_QUERY) return;
  m.onlineQuery = MUSIC_HOT_QUERY;
  m.hotPlatform = m.platform;
  const input = document.getElementById('music-online-input');
  if (input) input.value = MUSIC_HOT_QUERY;
  return searchOnlineMusic({ force: true });
}

async function searchOnlineMusic(options = {}) {
  const m = state.music;
  const force = !!(options && options.force);
  const query = String(m.onlineQuery || '').trim();
  if (!query) {
    toast('请先输入歌名、歌手或专辑', 3200);
    const input = document.getElementById('music-online-input');
    if (input) input.focus();
    return;
  }
  // 切换平台时允许打断上一次还在进行的搜索；旧结果通过 onlineSeq 丢弃。
  if (m.onlineLoading && !force) return;
  const seq = ++m.onlineSeq;
  m.onlineLoading = true;
  m.onlineSearched = true;
  m.onlineError = '';
  m.onlineNotice = '';
  m.onlineResults = [];
  if (state.view === 'music') renderMusicOnlineListDom();
  try {
    const results = await call('music_search_online', { platform: m.platform, query });
    if (seq !== m.onlineSeq) return;
    m.onlineResults = Array.isArray(results) ? results : [];
    // 后端在网易云风控（如 code -462）时会自动回退到酷我/酷狗，这里给用户一个明确提示。
    if (m.platform === 'netease' && m.onlineResults.length
      && m.onlineResults.every((s) => s && s.platform && s.platform !== 'netease')) {
      const fb = m.onlineResults[0].platform;
      const fbName = fb === 'kugou' ? '酷狗音乐' : (fb === 'kuwo' ? '酷我音乐' : fb);
      m.onlineNotice = `网易云音乐触发风控，已自动切换为${fbName}的搜索结果（可稍后再切回网易云重试）。`;
    }
  } catch (err) {
    if (seq !== m.onlineSeq) return;
    m.onlineResults = [];
    m.onlineError = typeof err === 'string' ? err : (err && err.message) || '搜索失败';
  } finally {
    if (seq === m.onlineSeq) {
      m.onlineLoading = false;
      if (state.view === 'music') renderMusicOnlineListDom();
    }
  }
}

async function downloadOnlineSong(song) {
  const m = state.music;
  const key = `${song.platform}:${song.id}`;
  if (m.onlineDownloading[key]) return;
  m.onlineDownloading[key] = true;
  if (state.view === 'music') renderMusicOnlineListDom();
  let ok = false;
  try {
    const res = await call('music_download_online', {
      platform: song.platform,
      id: song.id,
      title: song.title,
      artist: song.artist || '',
      album: song.album || '',
      durationMs: Number(song.durationMs) || 0,
    });
    ok = true;
    const saved = res && res.fileName ? res.fileName : song.title;
    const withLyric = res && res.lyricsSaved ? '（已匹配歌词）' : '';
    toast(`已下载：${saved}${withLyric}`, 5000);
  } catch (err) {
    const msg = typeof err === 'string' ? err : (err && err.message) || '下载失败';
    toast(msg, 9000);
  } finally {
    delete m.onlineDownloading[key];
  }
  if (ok) {
    // 下载完成刷新本地音乐库，切回「本地音乐」即可看到并播放。
    await loadMusicLibrary(true);
    if (state.view === 'music' && state.music.onlineMode) renderMusicOnlineListDom();
  } else if (state.view === 'music') {
    renderMusicOnlineListDom();
  }
}

function musicOnlineAdjacent(step) {
  const m = state.music;
  const list = m.onlineResults || [];
  if (!list.length || !m.onlineCurrent) return null;
  const idx = list.findIndex((s) => s.platform === m.onlineCurrent.platform && s.id === m.onlineCurrent.id);
  if (idx < 0) return null;
  const next = idx + step;
  if (next < 0 || next >= list.length) {
    if (m.repeat === 'off') return null;
    return list[(next + list.length) % list.length];
  }
  return list[next];
}

async function playOnlineSong(song) {
  const m = state.music;
  if (!song || !song.id) return;
  const key = `${song.platform}:${song.id}`;
  const currentKey = m.onlineCurrent && !m.currentPath
    ? `${m.onlineCurrent.platform}:${m.onlineCurrent.id}` : '';
  if (currentKey === key) {
    await musicToggle();
    return;
  }
  const seq = ++m.seq;
  m.onlineStreamSeq += 1;
  m.currentPath = '';
  m.currentIndex = -1;
  m.onlineCurrent = { ...song };
  m.currentTime = 0;
  m.duration = (Number(song.durationMs) || 0) / 1000;
  m.seeking = false;
  m.lyrics = null;
  m.lyricsLoading = true;
  m.activeLyric = -1;
  m.cover = song.cover || '';
  m.error = '';
  m.playing = false;
  try { musicAudio.pause(); } catch (_) { /* 忽略 */ }
  try { musicAudio.removeAttribute('src'); musicAudio.load(); } catch (_) { /* 忽略 */ }
  if (state.view === 'music') {
    if (m.onlineMode) renderMusicOnlineListDom();
    updateMusicCover();
    updateMusicControlButtons();
    renderMusicLyricsDom();
    syncMusicProgressUi();
    syncMusicLyricsUi(true);
  }
  renderMusicMini();

  // 歌词与音频流并行请求：歌词来自平台接口，失败时后端回退 LRCLIB。
  call('music_online_lyrics', {
    platform: song.platform,
    id: song.id,
    title: song.title || '',
    artist: song.artist || '',
    album: song.album || '',
    durationMs: Number(song.durationMs) || 0,
  })
    .then((data) => {
      if (m.seq !== seq || !m.onlineCurrent) return;
      m.lyrics = data && Array.isArray(data.lines)
        ? data
        : { source: 'none', synced: false, lines: [] };
      m.lyricsLoading = false;
      if (state.view === 'music') {
        renderMusicLyricsDom();
        syncMusicLyricsUi(true);
      }
    })
    .catch(() => {
      if (m.seq !== seq || !m.onlineCurrent) return;
      m.lyrics = { source: 'none', synced: false, lines: [] };
      m.lyricsLoading = false;
      if (state.view === 'music') renderMusicLyricsDom();
    });

  try {
    const info = await call('music_stream_url', { platform: song.platform, id: song.id });
    if (m.seq !== seq || !m.onlineCurrent) return;
    if (!info || !info.url) throw new Error('没有返回可播放地址');
    musicAudio.src = info.url;
    musicAudio.volume = m.volume / 100;
    musicAudio.load();
    if (state.view === 'music' && m.onlineMode) renderMusicOnlineListDom();
    updateMusicControlButtons();
    renderMusicMini();
    await musicAudio.play();
  } catch (err) {
    if (m.seq !== seq) return;
    m.lyricsLoading = false;
    const msg = typeof err === 'string' ? err : (err && err.message) || '获取在线播放地址失败';
    m.error = `在线播放失败：${msg}`;
    m.playing = false;
    updateMusicPlayStateUi();
    if (state.view === 'music') {
      if (m.onlineMode) renderMusicOnlineListDom();
      updateMusicCover();
      renderMusicLyricsDom();
    }
    toast(m.error, 9000);
  }
}

function renderMusicTrackListDom() {
  const list = document.getElementById('music-track-list');
  if (!list) return;
  const m = state.music;
  const scrollTop = list.scrollTop;
  const lib = m.library || { exists: false, dir: '' };
  if (!lib.exists) {
    list.innerHTML = `<div class="music-empty">没有找到音乐文件夹：<br><b>${esc(lib.dir || m.defaultDir || '')}</b><br>把音乐文件放进去，或点击右上角「选择文件夹」。</div>`;
    return;
  }
  if (!m.tracks.length) {
    list.innerHTML = '<div class="music-empty">这个文件夹里没有音频文件。<br>支持 mp3 / flac / wav / ogg / m4a / aac / opus，<br>把歌曲复制进去后点「重新扫描」。</div>';
    return;
  }
  const tracks = musicFilteredTracks();
  if (!tracks.length) {
    list.innerHTML = `<div class="music-empty">没有匹配「${esc(m.query)}」的歌曲。</div>`;
    return;
  }
  list.innerHTML = tracks.map((t) => {
    const active = t.path === m.currentPath;
    const cachedCover = musicCoverCache.get(t.path) || '';
    const coverHtml = cachedCover
      ? `<img src="${esc(cachedCover)}" alt="" loading="lazy" />`
      : musicCoverNoteHtml();
    const playingBadge = active
      ? `<span class="music-track-active-badge">${m.playing ? '<span class="music-eq"><i></i><i></i><i></i></span>' : `<span class="music-idx-play">${MUSIC_ICONS.play}</span>`}</span>`
      : '';
    return `<button class="music-track ${active ? 'active' : ''}" type="button" data-music-path="${esc(t.path)}" title="${esc(t.title)}${t.artist ? ' · ' + esc(t.artist) : ''}">
      <span class="music-track-cover" data-cover-path="${esc(t.path)}">
        <span class="music-cover-slot">${coverHtml}</span>
        ${playingBadge}
      </span>
      <span class="music-track-main">
        <span class="music-track-title">${esc(t.title)}</span>
        <span class="music-track-sub">${esc(musicTrackSub(t))}</span>
      </span>
      <span class="music-track-side">
        ${t.hasLyrics ? '<span class="music-lyr-tag">词</span>' : ''}
        <span class="music-track-dur">${musicFmtTrackDuration(t.durationMs)}</span>
      </span>
    </button>`;
  }).join('');
  list.scrollTop = scrollTop;
  // 只为滚动可见的歌曲解码封面，避免大音乐库卡顿。
  setupMusicListCovers(list);
}

function updateMusicCover() {
  const m = state.music;
  const box = document.getElementById('music-cover');
  if (box) {
    box.classList.toggle('playing', m.playing);
    box.innerHTML = m.cover
      ? `<img src="${esc(m.cover)}" alt="封面" />`
      : '<span class="music-cover-ph">♪</span>';
  }
  const track = musicCurrentTrack();
  const titleEl = document.getElementById('music-now-title');
  if (titleEl) titleEl.textContent = track ? track.title : '还没有选择歌曲';
  const subEl = document.getElementById('music-now-sub');
  if (subEl) {
    const sub = track
      ? (track.online ? `在线播放 · ${musicTrackSub(track)}` : musicTrackSub(track))
      : (m.onlineMode ? '点搜索结果右侧「播放」即可在线听，无需下载' : '从左侧列表选一首歌开始播放');
    subEl.textContent = sub;
  }
  const errEl = document.getElementById('music-error');
  if (errEl) {
    errEl.textContent = m.error || '';
    errEl.style.display = m.error ? '' : 'none';
  }
}

function updateMusicControlButtons() {
  const m = state.music;
  const track = musicCurrentTrack();
  const hasTrack = !!track;
  const online = !!(track && track.online);
  const canPlay = hasTrack || (m.onlineMode && m.onlineResults.length > 0);
  const canNext = online ? !!musicOnlineAdjacent(1) : m.tracks.length > 0;
  const playBtn = document.getElementById('music-play');
  if (playBtn) {
    playBtn.innerHTML = m.playing ? MUSIC_ICONS.pause : MUSIC_ICONS.play;
    playBtn.disabled = !canPlay;
  }
  const prevBtn = document.getElementById('music-prev');
  if (prevBtn) prevBtn.disabled = online ? !musicOnlineAdjacent(-1) : !hasTrack;
  const nextBtn = document.getElementById('music-next');
  if (nextBtn) nextBtn.disabled = !canNext;
  const shuffleBtn = document.getElementById('music-shuffle');
  if (shuffleBtn) shuffleBtn.classList.toggle('active', !!m.shuffle);
  const repeatBtn = document.getElementById('music-repeat');
  if (repeatBtn) {
    repeatBtn.innerHTML = m.repeat === 'one' ? MUSIC_ICONS.repeatOne : MUSIC_ICONS.repeat;
    repeatBtn.classList.toggle('active', m.repeat !== 'off');
    repeatBtn.title = `播放模式：${musicRepeatTitle()}`;
  }
  const cover = document.getElementById('music-cover');
  if (cover) cover.classList.toggle('playing', m.playing);
  updateMusicCover();
}

function renderMusicLyricsDom() {
  const m = state.music;
  const box = document.getElementById('music-lyrics');
  const badge = document.getElementById('music-lyrics-src');
  if (!box) return;
  if (m.lyricsLoading) {
    box.innerHTML = '<div class="music-lyrics-empty">正在读取歌词（本地没有时会自动联网匹配）…</div>';
    if (badge) badge.textContent = '读取中…';
    return;
  }
  const lyrics = m.lyrics;
  if (!lyrics || !Array.isArray(lyrics.lines) || !lyrics.lines.length) {
    box.innerHTML = musicIsOnlineTrack()
      ? '<div class="music-lyrics-empty">暂无歌词\n在线歌词平台和公开歌词库都没有匹配到这首歌的歌词。</div>'
      : '<div class="music-lyrics-empty">暂无歌词\n未找到同名 .lrc 或内嵌歌词，在线歌词库也没有匹配到；可以把同名 .lrc 文件放到歌曲所在文件夹。</div>';
    if (badge) badge.textContent = '暂无歌词';
    return;
  }
  if (badge) {
    if (lyrics.source === 'lrc') badge.textContent = '本地 .lrc';
    else if (lyrics.source === 'embedded') badge.textContent = '内嵌歌词';
    else if (lyrics.source === 'online') badge.textContent = '在线歌词';
    else badge.textContent = lyrics.synced ? '同步歌词' : '纯文本歌词';
  }
  const synced = !!lyrics.synced;
  box.innerHTML = lyrics.lines.map((line, i) => {
    const t = line.timeMs;
    const timed = synced && t != null;
    return `<div class="music-lyric-line ${timed ? 'synced' : ''}"${timed ? ` data-lyric-time="${Number(t)}"` : ''} data-lyric-index="${i}">${esc(line.text)}</div>`;
  }).join('');
  m.activeLyric = -1;
  box.scrollTop = 0;
}

function syncMusicLyricsUi(forceScroll = false) {
  const m = state.music;
  const box = document.getElementById('music-lyrics');
  const lyrics = m.lyrics;
  if (!box || !lyrics || !Array.isArray(lyrics.lines) || !lyrics.lines.length || !lyrics.synced) return;
  const t = Math.max(0, (m.currentTime || 0) * 1000);
  let idx = -1;
  for (let i = 0; i < lyrics.lines.length; i += 1) {
    const ms = lyrics.lines[i].timeMs;
    if (ms == null) continue;
    if (ms <= t) idx = i;
    else break;
  }
  if (idx === m.activeLyric && !forceScroll) return;
  m.activeLyric = idx;
  box.querySelectorAll('.music-lyric-line').forEach((el, i) => {
    el.classList.toggle('active', i === idx);
  });
  const active = box.querySelector(`.music-lyric-line[data-lyric-index="${idx}"]`);
  if (active) {
    const top = active.offsetTop - box.clientHeight / 2 + active.offsetHeight / 2;
    try {
      box.scrollTo({ top: Math.max(0, top), behavior: forceScroll ? 'auto' : 'smooth' });
    } catch (_) {
      box.scrollTop = Math.max(0, top);
    }
  } else if (forceScroll) {
    box.scrollTop = 0;
  }
}

function syncMusicProgressUi() {
  const m = state.music;
  const dur = Number.isFinite(musicAudio.duration) && musicAudio.duration > 0
    ? musicAudio.duration : m.duration;
  m.duration = dur || 0;
  const cur = document.getElementById('music-cur');
  if (cur) cur.textContent = musicFmtClock(m.currentTime);
  const durEl = document.getElementById('music-dur');
  if (durEl) durEl.textContent = musicFmtClock(m.duration);
  const seek = document.getElementById('music-seek');
  if (seek && !m.seeking) {
    seek.value = m.duration > 0
      ? String(Math.max(0, Math.min(1000, Math.round((m.currentTime / m.duration) * 1000))))
      : '0';
  }
  const fill = document.getElementById('music-mini-fill');
  if (fill) {
    const pct = m.duration > 0 ? Math.max(0, Math.min(100, (m.currentTime / m.duration) * 100)) : 0;
    fill.style.width = `${pct.toFixed(1)}%`;
  }
  const track = musicCurrentTrack();
  if (track && track.durationMs === 0 && m.duration > 0 && state.view === 'music') {
    const row = document.querySelector('.music-track.active .music-track-dur');
    if (row) row.textContent = musicFmtClock(m.duration);
  }
}

function renderMusicMini() {
  const root = document.getElementById('music-mini');
  if (!root) return;
  const m = state.music;
  const track = musicCurrentTrack();
  const show = !!track && state.view !== 'music';
  root.classList.toggle('hidden', !show);
  document.body.classList.toggle('has-music-mini', show);
  if (!show) {
    root.innerHTML = '';
    return;
  }
  root.innerHTML = `
    <div class="music-mini-cover">${m.cover ? `<img src="${esc(m.cover)}" alt="" />` : '♪'}</div>
    <button class="music-mini-btn" id="mini-prev" type="button" title="上一首">${MUSIC_ICONS.prev}</button>
    <button class="music-mini-btn" id="mini-play" type="button" title="播放/暂停">${m.playing ? MUSIC_ICONS.pause : MUSIC_ICONS.play}</button>
    <button class="music-mini-btn" id="mini-next" type="button" title="下一首">${MUSIC_ICONS.next}</button>
    <div class="music-mini-main" id="mini-open" title="打开音乐页">
      <div class="music-mini-title">${esc(track.title)}</div>
      <div class="music-mini-sub">${esc(track.artist || track.album || track.fileName)}</div>
      <div class="music-mini-bar"><i id="music-mini-fill"></i></div>
    </div>
    <button class="music-mini-btn close" id="mini-close" type="button" title="停止播放">×</button>`;
  const bind = (id, fn) => {
    const el = root.querySelector('#' + id);
    if (el) el.onclick = fn;
  };
  bind('mini-prev', (e) => { e.stopPropagation(); musicPrev(); });
  bind('mini-play', (e) => { e.stopPropagation(); musicToggle(); });
  bind('mini-next', (e) => { e.stopPropagation(); musicNext(false); });
  bind('mini-open', () => switchView('music'));
  bind('mini-close', (e) => { e.stopPropagation(); stopMusic(); });
  syncMusicProgressUi();
}

async function loadMusicTrack(path, { play = true } = {}) {
  const m = state.music;
  const track = m.tracks.find((t) => t.path === path);
  if (!track) return;
  const seq = ++m.seq;
  m.onlineStreamSeq += 1;
  m.onlineCurrent = null;
  m.currentPath = path;
  m.currentIndex = m.tracks.indexOf(track);
  m.currentTime = 0;
  m.duration = (Number(track.durationMs) || 0) / 1000;
  m.seeking = false;
  m.lyrics = null;
  m.lyricsLoading = true;
  m.activeLyric = -1;
  m.cover = '';
  m.error = '';
  m.playing = false;
  try { localStorage.setItem('mcw.music.last', path); } catch (_) { /* 忽略 */ }
  try {
    musicAudio.pause();
    musicAudio.src = musicFileUrl(path);
    musicAudio.volume = m.volume / 100;
    musicAudio.load();
  } catch (_) {
    m.error = musicPlaybackErrorText(track);
  }

  if (state.view === 'music') {
    renderMusicTrackListDom();
    updateMusicControlButtons();
    renderMusicLyricsDom();
    syncMusicProgressUi();
    syncMusicLyricsUi(true);
  }
  renderMusicMini();

  call('music_lyrics', { path })
    .then((data) => {
      if (m.seq !== seq || m.currentPath !== path) return;
      m.lyrics = data && Array.isArray(data.lines)
        ? data
        : { source: 'none', synced: false, lines: [] };
      m.lyricsLoading = false;
      if (state.view === 'music') {
        renderMusicLyricsDom();
        syncMusicLyricsUi(true);
      }
    })
    .catch(() => {
      if (m.seq !== seq || m.currentPath !== path) return;
      m.lyrics = { source: 'none', synced: false, lines: [] };
      m.lyricsLoading = false;
      if (state.view === 'music') renderMusicLyricsDom();
    });

  const applyCurrentCover = (url) => {
    if (m.seq !== seq || m.currentPath !== path) return;
    m.cover = url || '';
    updateMusicCover();
    renderMusicMini();
  };
  if (musicCoverCache.has(path)) {
    applyCurrentCover(musicCoverCache.get(path));
  } else {
    invoke('music_cover', { path })
      .then((url) => {
        rememberMusicCover(path, url || '');
        applyCurrentCover(url);
        paintMusicCoverPath(path);
      })
      .catch(() => {
        rememberMusicCover(path, '');
        applyCurrentCover('');
        paintMusicCoverPath(path);
      });
  }

  if (play) {
    try {
      await musicAudio.play();
    } catch (err) {
      if (m.seq !== seq) return;
      handleMusicAudioError(err);
    }
  }
}

async function musicToggle() {
  const m = state.music;
  if (!musicCurrentTrack()) {
    if (m.onlineMode && m.onlineResults.length) {
      await playOnlineSong(m.onlineResults[0]);
      return;
    }
    if (m.onlineCurrent) {
      await playOnlineSong(m.onlineCurrent);
      return;
    }
    const list = musicFilteredTracks();
    if (!list.length) {
      toast(m.onlineMode ? '先搜索并选择一首在线歌曲' : '音乐文件夹里还没有可播放的歌曲');
      return;
    }
    await loadMusicTrack(list[0].path, { play: true });
    return;
  }
  if (musicAudio.paused || musicAudio.ended) {
    try {
      if (musicAudio.ended) musicAudio.currentTime = 0;
      await musicAudio.play();
    } catch (err) {
      handleMusicAudioError(err);
    }
  } else {
    musicAudio.pause();
  }
}

function musicNext(auto = false) {
  const m = state.music;
  if (musicIsOnlineTrack()) {
    const next = musicOnlineAdjacent(1);
    if (next) {
      playOnlineSong(next);
      return;
    }
    if (auto) {
      m.playing = false;
      m.currentTime = 0;
      updateMusicPlayStateUi();
      if (state.view === 'music') {
        syncMusicProgressUi();
        syncMusicLyricsUi(true);
      }
    }
    return;
  }
  const list = m.tracks;
  if (!list.length) return;
  if (!m.currentPath) {
    loadMusicTrack(list[0].path, { play: true });
    return;
  }
  const idx = m.currentIndex >= 0 ? m.currentIndex : 0;
  if (m.shuffle && list.length > 1) {
    let n = idx;
    let guard = 0;
    while (n === idx && guard < 20) {
      n = Math.floor(Math.random() * list.length);
      guard += 1;
    }
    loadMusicTrack(list[n].path, { play: true });
    return;
  }
  let next = idx + 1;
  if (next >= list.length) {
    if (auto && m.repeat === 'off') {
      m.playing = false;
      m.currentTime = 0;
      updateMusicPlayStateUi();
      if (state.view === 'music') {
        syncMusicProgressUi();
        syncMusicLyricsUi(true);
      }
      return;
    }
    next = 0;
  }
  loadMusicTrack(list[next].path, { play: true });
}

function musicPrev() {
  const m = state.music;
  if (musicIsOnlineTrack()) {
    if ((musicAudio.currentTime || 0) > 3) {
      try { musicAudio.currentTime = 0; } catch (_) { /* 忽略 */ }
      m.currentTime = 0;
      if (state.view === 'music') {
        syncMusicProgressUi();
        syncMusicLyricsUi(true);
      }
      return;
    }
    const prev = musicOnlineAdjacent(-1);
    if (prev) playOnlineSong(prev);
    return;
  }
  const list = m.tracks;
  if (!list.length) return;
  if (!m.currentPath) {
    loadMusicTrack(list[0].path, { play: true });
    return;
  }
  if ((musicAudio.currentTime || 0) > 3) {
    try { musicAudio.currentTime = 0; } catch (_) { /* 忽略 */ }
    m.currentTime = 0;
    if (state.view === 'music') {
      syncMusicProgressUi();
      syncMusicLyricsUi(true);
    }
    return;
  }
  const idx = m.currentIndex >= 0 ? m.currentIndex : 0;
  if (m.shuffle && list.length > 1) {
    let n = idx;
    let guard = 0;
    while (n === idx && guard < 20) {
      n = Math.floor(Math.random() * list.length);
      guard += 1;
    }
    loadMusicTrack(list[n].path, { play: true });
    return;
  }
  const prev = (idx - 1 + list.length) % list.length;
  loadMusicTrack(list[prev].path, { play: true });
}

function stopMusic() {
  const m = state.music;
  m.seq += 1;
  m.onlineStreamSeq += 1;
  m.playing = false;
  m.currentPath = '';
  m.onlineCurrent = null;
  m.currentIndex = -1;
  m.currentTime = 0;
  m.duration = 0;
  m.lyrics = null;
  m.lyricsLoading = false;
  m.activeLyric = -1;
  m.cover = '';
  m.error = '';
  try { musicAudio.pause(); } catch (_) { /* 忽略 */ }
  try {
    musicAudio.removeAttribute('src');
    musicAudio.load();
  } catch (_) { /* 忽略 */ }
  try { localStorage.removeItem('mcw.music.last'); } catch (_) { /* 忽略 */ }
  if (state.view === 'music') render();
  else renderMusicMini();
}

function updateMusicPlayStateUi() {
  const m = state.music;
  m.playing = !musicAudio.paused && !musicAudio.ended;
  updateMusicControlButtons();
  if (state.view === 'music') {
    renderMusicTrackListDom();
    syncMusicProgressUi();
  }
  renderMusicMini();
}
/* ---------------- 初始化 ---------------- */
// 普通版与 Pro 版共用同一套前端资源，但 Pro 的外壳只能在 Pro 二进制里出现。
// 用可执行文件名判断，避免普通版发布包意外带出“工作室”入口。
function applyBuildShell(isPro) {
  state.isPro = Boolean(isPro);
  document.body.classList.toggle('pro-build', state.isPro);
  document.getElementById('mode-bar')?.classList.toggle('hidden', !state.isPro);
  document.getElementById('side-nav')?.classList.toggle('hidden', !state.isPro);
  document.getElementById('nav-bar')?.classList.toggle('hidden', state.isPro);
  if (!state.isPro) {
    document.getElementById('studio-shell')?.classList.add('hidden');
  }
}

// 把未捕获的前端异常直接显示出来，避免按钮点了没反应却没有任何提示。
window.addEventListener('error', (event) => {
  const msg = event && (event.message || (event.error && event.error.message));
  if (msg) toast(`界面错误：${msg}`, 9000);
});
window.addEventListener('unhandledrejection', (event) => {
  const reason = event && event.reason;
  const msg = typeof reason === 'string' ? reason : (reason && reason.message);
  if (msg) toast(`界面错误：${msg}`, 9000);
});

async function checkPendingGameExit() {
  try {
    const pending = await invoke('take_pending_game_exit');
    if (!pending) return;
    uiDiag(`[ui] 监控程序送回异常退出报告 version=${pending.versionId || ''} code=${pending.code}`);
    if (pending.versionId && Array.isArray(state.localVersions)
        && state.localVersions.some((v) => v.id === pending.versionId)) {
      state.selectedInstance = pending.versionId;
    }
    showLaunchDiagnosis(pending);
  } catch (err) {
    uiDiag(`[ui] 读取异常退出报告失败：${(err && (err.message || err)) || 'unknown'}`);
  }
}

async function init() {
  // 界面语言：默认跟随电脑系统语言（由后端读取系统 Locale），也可在设置里手动指定。
  if (window.LauncherI18n) {
    const systemLocale = await call('system_locale').catch(() => navigator.language || 'en-US');
    window.LauncherI18n.init({ systemLocale });
  }
  const isPro = await call('is_pro_build').catch(() => false);
  applyBuildShell(isPro);
  document.querySelectorAll('.nav-btn').forEach((b) => {
    b.addEventListener('click', () => switchView(b.dataset.view));
  });
  document.querySelectorAll('.mode-btn').forEach((b) => {
    b.addEventListener('click', () => setAppMode(b.dataset.mode));
  });
  setAppMode('launcher');

  // 后端依赖下载进度：驱动当前任务的进度条。
  const tauriEvent = (window.__TAURI__ && window.__TAURI__.event) || null;
  if (tauriEvent) {
    const applyProgress = (channel, p, cap = 95) => {
      const id = state.taskChannels[channel];
      const total = Number(p.total) || 0;
      const done = Number(p.done) || 0;
      const explicit = Number(p.progress);
      const pct = Number.isFinite(explicit) && explicit > 0
        ? Math.min(cap, Math.max(1, Math.round(explicit)))
        : total > 0 ? Math.min(cap, 6 + Math.round((done / total) * (cap - 6))) : 35;
      const detail = p.detail ? ` · ${p.detail}` : '';
      // 只有事件真的带字节字段时才更新，避免“解压/校验”阶段把已下载量清零。
      const bytes = (p.bytes_done != null || p.bytes_total != null)
        ? { done: p.bytes_done, total: p.bytes_total }
        : null;
      if (id) updateTask(
        id, pct,
        `${p.stage || '下载中'}${total ? ` ${done}/${total}` : ''}${detail}`,
        'running',
        bytes,
      );
      if (channel === 'launch') {
        setLaunchProgress(pct, `${p.stage || '正在启动'}${detail}`, true);
      }
      return { pct, text: `${p.stage || '下载中'}${detail}` };
    };
    const onProvision = (e) => {
      // 加载器安装现在也会在安装阶段补齐 libraries/assets，事件要回到
      // 当前真正持有任务栏的通道，不能一律记到“游戏下载”。
      const channel = state.provisionChannel
        || (state.taskChannels.launch ? 'launch'
          : state.taskChannels.modpack ? 'modpack'
          : state.taskChannels.loader ? 'loader'
          : 'game');
      const payload = { ...((e && e.payload) || {}) };
      const total = Number(payload.total) || 0;
      const done = Number(payload.done) || 0;
      const base = channel === 'loader' ? 55 : channel === 'modpack' ? 40 : 6;
      if (total > 0) {
        payload.progress = provisionPercent(String(payload.stage || ''), done, total, base, 95);
      }
      applyProgress(channel, payload, 95);
    };
    tauriEvent.listen('provision-progress', onProvision).catch(() => { /* 权限缺失时忽略，不影响主流程 */ });
    tauriEvent.listen('modpack-progress', (e) => applyProgress('modpack', (e && e.payload) || {}, 95)).catch(() => {});
    // 加载器阶段先走到 50；后续 provision 的依赖/资源阶段从 55 接到 95。
    tauriEvent.listen('loader-progress', (e) => applyProgress('loader', (e && e.payload) || {}, 50)).catch(() => {});
    tauriEvent.listen('content-progress', (e) => applyProgress('content', (e && e.payload) || {}, 92)).catch(() => {});
    tauriEvent.listen('optimize-progress', (e) => { const p = (e && e.payload) || {}; if (p.percent != null) p.progress = p.percent; applyProgress('content', p, 95); }).catch(() => {});
    tauriEvent.listen('content-dependencies', (e) => {
      const p = (e && e.payload) || {};
      const installed = (p.installed || []).filter(Boolean);
      const warnings = (p.warnings || []).filter(Boolean);
      if (installed.length) toast(`已自动安装必需前置：${installed.join('、')}`, 6000);
      if (warnings.length) toast(`有前置未能自动安装：${warnings.slice(0, 2).join('；')}`, 9000);
    }).catch(() => {});
    tauriEvent.listen('java-progress', (e) => applyProgress('java', (e && e.payload) || {}, 98)).catch(() => {});
    tauriEvent.listen('game-exit', (e) => {
      const p = (e && e.payload) || {};
      const summary = (p.diagnosis && p.diagnosis.summary) || '游戏异常退出';
      state.launchExited = true;
      // 游戏刚拉起就崩溃时，启动任务此前已被标成“已完成”，这里同步改成失败并收起进度条。
      setLaunchProgress(0, '游戏异常退出，请看问题提示', false);
      const t = state.tasks.find((x) => x.id === state.lastLaunchTaskId);
      if (t && (t.status === 'done' || t.status === 'running')) {
        t.status = 'failed';
        t.progress = 0;
        t.detail = summary;
        t.error = summary;
        t.finishedAt = Date.now();
        renderTasks();
        renderTaskDock();
      }
      showLaunchDiagnosis(p);
    }).catch(() => {});
    tauriEvent.listen('update-progress', (e) => {
      const p = (e && e.payload) || {};
      const total = Number(p.total) || 0;
      const bytes = Number(p.bytes) || 0;
      applyProgress('update', {
        stage: p.message || '正在下载启动器更新…',
        total,
        done: bytes,
        bytes_done: bytes,
        bytes_total: total,
      }, 93);
    }).catch(() => {});
    tauriEvent.listen('server-log', (e) => {
      const p = (e && e.payload) || {};
      if (p.id && p.id === state.serverSelected) appendServerLog(p.line);
    }).catch(() => {});
    tauriEvent.listen('server-status', (e) => {
      const p = (e && e.payload) || {};
      if (!p.id) return;
      const status = p.status || {};
      const item = serverById(p.id);
      if (item) item.status = status;
      // 非当前选中的服务器也要更新左侧列表状态，否则后台自动重启/就绪后
      // 列表会一直停在“启动中…”，看起来像服务器没有启动。
      if (p.id !== state.serverSelected) {
        updateServerStatusUi();
        return;
      }
      state.serverStatus = status;
      if (status.ready) state.serverWasReady = true;
      if (!status.running) state.serverWasReady = false;
      updateServerStatusUi();
      if (p.restarting) {
        toast(`服务器异常退出，5 秒后自动重启（第 ${p.attempt || 1}/3 次）`, 5000);
      } else if (p.autoRestartFailed) {
        toast(p.message || '服务器自动重启失败，请查看控制台日志', 8000);
      } else if (!status.running && p.exitCode != null && p.exitCode !== 0) {
        toast(`服务器进程已退出（退出码 ${p.exitCode}），请查看控制台日志`, 6000);
      }
      if (state.view === 'server' && state.serverTab === 'music') refreshServerMusicState(p.id);
    }).catch(() => {});
    tauriEvent.listen('server-music-state', (e) => {
      const p = (e && e.payload) || {};
      if (!p.id || p.id !== state.serverSelected) return;
      setServerMusicState(p.id, p.state);
      if (state.view === 'server' && state.serverTab === 'music' && !state.serverMusicBusy) renderServerTab();
    }).catch(() => {});
    tauriEvent.listen('server-progress', (e) => {
      const p = (e && e.payload) || {};
      const text = document.getElementById('srv-create-progress-text');
      const bar = document.getElementById('srv-create-progress-bar');
      if (text) text.textContent = `${p.stage || '正在创建'}${p.detail ? ' · ' + p.detail : ''}`;
      if (bar && p.progress != null) bar.style.width = `${Math.max(2, Math.min(100, Number(p.progress) || 0))}%`;
    }).catch(() => {});
  }

  try {
    state.config = await call('get_config');
    state.launcherVersion = await call('launcher_version').catch(() => '');
    state.accounts = await call('list_accounts');
    state.localVersions = await call('list_local_versions');
  } catch (_) { /* 占位容错 */ }
  setupMusicAudio();
  updateModeVersion();
  applyBackground();
  setupNativeFileDrop();
  // 每分钟重新检测天气与时段，满足“背景每分钟刷新”的要求。
  setInterval(applyBackground, 60_000);
  // 录屏状态每秒轮询：驱动状态栏 REC 指示与录屏页计时。
  refreshRecordingStatus();
  setInterval(() => refreshRecordingStatus(), 1000);
  render();
  restoreDownloadQueue();
  // 启动后延迟检查，先让主界面渲染出来；无新版时完全静默。
  setTimeout(() => checkLauncherUpdate(false), 1200);
  // 如果本次是由轻量监控程序因游戏异常退出而重新拉起的，弹出日志诊断。
  setTimeout(checkPendingGameExit, 300);
}

init();
