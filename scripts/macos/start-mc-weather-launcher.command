#!/bin/bash
# ============================================================
#  MC Weather Launcher - macOS 启动脚本
#  适用: MC Weather Launcher 0.9.x (Tauri 2, 未签名 / 未公证)
#
#  用法:
#    ./start-mc-weather-launcher.command            直接启动（自动修复 Gatekeeper 隔离）
#    ./start-mc-weather-launcher.command --install  下载对应架构的 dmg 并安装到 ~/Applications
#    ./start-mc-weather-launcher.command --log      启动并把标准输出/错误写入日志
#    ./start-mc-weather-launcher.command --fix      只清除隔离属性，不启动
#    ./start-mc-weather-launcher.command --diag     打印诊断信息
#    ./start-mc-weather-launcher.command --uninstall 卸载
#
#  在访达里双击本文件即可运行（需要先在「终端」里 chmod +x 一次）
# ============================================================

set -u

APP_NAME="MC Weather Launcher"
APP_BUNDLE="${APP_NAME}.app"
REPO="TaijiSectLeader/rustmc-launcher"
API_LATEST="https://api.github.com/repos/${REPO}/releases/latest"
LOG_DIR="${HOME}/Library/Logs/MCWeatherLauncher"
LOG_FILE="${LOG_DIR}/launcher.log"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ---------- 输出辅助 ----------
info()  { printf '\033[36m[信息]\033[0m %s\n' "$*"; }
ok()    { printf '\033[32m[成功]\033[0m %s\n' "$*"; }
warn()  { printf '\033[33m[注意]\033[0m %s\n' "$*"; }
err()   { printf '\033[31m[错误]\033[0m %s\n' "$*" >&2; }
step()  { printf '\n\033[1m>> %s\033[0m\n' "$*"; }

pause_exit() {
  # 双击运行时窗口会立刻关闭，留个停顿方便看报错
  if [ -t 0 ]; then
    printf '\n按回车键关闭窗口...'
    read -r _ || true
  fi
  exit "${1:-0}"
}

# ---------- 环境检测 ----------
detect_arch() {
  # 在 Apple Silicon 上通过 Rosetta 运行 x86_64 shell 时，uname -m 会返回 x86_64
  if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = "1" ]; then
    ARCH_HW="arm64"
    DMG_TAG="aarch64"
  else
    case "$(uname -m)" in
      arm64)  ARCH_HW="arm64";  DMG_TAG="aarch64" ;;
      x86_64) ARCH_HW="x86_64"; DMG_TAG="x64" ;;
      *)      ARCH_HW="$(uname -m)"; DMG_TAG="x64" ;;
    esac
  fi
}

check_macos() {
  local ver
  ver="$(sw_vers -productVersion 2>/dev/null || echo "0")"
  case "$ver" in
    1[0-9].*|11.*|12.*|13.*|14.*|15.*|2[0-9].*) : ;;
    *) warn "当前 macOS 版本 ${ver}，本项目面向 macOS 10.15 及以上构建。" ;;
  esac
}

# ---------- 查找已安装的 App ----------
find_app() {
  local candidates=(
    "${SCRIPT_DIR}/${APP_BUNDLE}"
    "${SCRIPT_DIR}/../${APP_BUNDLE}"
    "/Applications/${APP_BUNDLE}"
    "${HOME}/Applications/${APP_BUNDLE}"
  )
  local p
  for p in "${candidates[@]}"; do
    if [ -d "$p" ]; then
      printf '%s' "$p"
      return 0
    fi
  done
  # 已挂载的 dmg 卷里
  for p in /Volumes/*/"${APP_BUNDLE}"; do
    if [ -d "$p" ]; then
      printf '%s' "$p"
      return 0
    fi
  done
  return 1
}

# ---------- 清除隔离属性 ----------
fix_quarantine() {
  local app="$1"
  step "检查 Gatekeeper 隔离属性"

  if xattr "$app" 2>/dev/null | grep -q "com.apple.quarantine"; then
    warn "检测到 com.apple.quarantine（macOS 从网络下载的文件会被打上此标记）"
    if xattr -dr com.apple.quarantine "$app" 2>/dev/null; then
      ok "已清除隔离属性"
    else
      err "清除失败，可能没有写入权限。请手动执行："
      printf '    sudo xattr -dr com.apple.quarantine "%s"\n' "$app"
      return 1
    fi
  else
    ok "无隔离属性，可以直接启动"
  fi

  # 签名状态仅做说明，不做阻断
  if codesign -dv "$app" >/dev/null 2>&1; then
    local auth
    auth="$(codesign -dv "$app" 2>&1 | grep -i "^Authority" | head -1 || true)"
    if [ -n "$auth" ]; then
      info "签名：${auth#*=}"
    else
      info "签名：ad-hoc（临时签名，未使用开发者证书）"
    fi
  else
    info "签名：未签名"
  fi

  # 公证状态
  if spctl -a -vv "$app" >/dev/null 2>&1; then
    ok "Gatekeeper 评估：已通过"
  else
    warn "Gatekeeper 评估：未通过（未公证，属预期情况，清除隔离后仍可运行）"
    info "首次打开若被拦下，去「系统设置 → 隐私与安全性」点「仍要打开」"
  fi
  return 0
}

# ---------- 打开 App ----------
launch_app() {
  local app="$1"
  local want_log="${2:-no}"

  if [ "$want_log" = "yes" ]; then
    mkdir -p "$LOG_DIR"
    local bin
    bin="$(find "$app/Contents/MacOS" -maxdepth 1 -type f -perm -111 2>/dev/null | head -1)"
    if [ -z "$bin" ]; then
      err "找不到可执行文件，改为常规方式启动"
      open "$app"
      return $?
    fi
    info "日志输出：${LOG_FILE}"
    printf '\n===== %s 启动 =====\n' "$(date '+%Y-%m-%d %H:%M:%S')" >> "$LOG_FILE"
    nohup "$bin" >> "$LOG_FILE" 2>&1 &
    ok "已启动（后台运行，PID $!）"
    return 0
  fi

  open "$app"
  ok "已请求启动 ${APP_NAME}"
}

# ---------- 下载安装 ----------
install_app() {
  step "下载并安装（架构：${ARCH_HW}，包标记：${DMG_TAG}）"

  local url=""
  # 优先用 API（有速率限制），失败则退回解析 releases 页面
  url="$(curl -fsSL -A "MCWeatherLauncher-macOS-script" "$API_LATEST" 2>/dev/null \
         | grep -o "https://[^\"]*_${DMG_TAG}\.dmg" | head -1)"
  if [ -z "$url" ]; then
    warn "API 不可用（可能被限流），改用发布页解析"
    local tag
    tag="$(curl -fsSL -A "MCWeatherLauncher-macOS-script" "https://github.com/${REPO}/releases/latest" 2>/dev/null \
           | grep -o 'expanded_assets/[^"]*' | head -1 | sed 's#expanded_assets/##')"
    if [ -n "$tag" ]; then
      info "最新版本标签：${tag}"
      url="$(curl -fsSL -A "MCWeatherLauncher-macOS-script" \
             "https://github.com/${REPO}/releases/expanded_assets/${tag}" 2>/dev/null \
             | grep -o "/${REPO}/releases/download/[^\"]*_${DMG_TAG}\.dmg" | head -1)"
      [ -n "$url" ] && url="https://github.com${url}"
    fi
  fi
  if [ -z "$url" ]; then
    err "无法获取 dmg 地址（网络受限？）"
    info "可手动下载：https://github.com/${REPO}/releases"
    return 1
  fi
  info "下载地址：${url}"

  local tmpdmg
  tmpdmg="$(mktemp -t mcw)"'.dmg'
  if ! curl -fL --progress-bar -o "$tmpdmg" "$url"; then
    err "下载失败"
    rm -f "$tmpdmg"
    return 1
  fi

  step "挂载磁盘映像"
  local mount_point
  mount_point="$(hdiutil attach -nobrowse -quiet "$tmpdmg" 2>/dev/null | tail -1 | awk '{print $NF}')"
  if [ -z "$mount_point" ] || [ ! -d "$mount_point" ]; then
    err "挂载失败"
    rm -f "$tmpdmg"
    return 1
  fi
  info "挂载于：${mount_point}"

  local src="${mount_point}/${APP_BUNDLE}"
  if [ ! -d "$src" ]; then
    err "映像内未找到 ${APP_BUNDLE}"
    hdiutil detach "$mount_point" -quiet 2>/dev/null || true
    rm -f "$tmpdmg"
    return 1
  fi

  local dest_dir="${HOME}/Applications"
  mkdir -p "$dest_dir"
  local dest="${dest_dir}/${APP_BUNDLE}"

  step "复制到 ${dest}"
  if [ -d "$dest" ]; then
    warn "已存在旧版本，先移除"
    rm -rf "$dest"
  fi
  if ! cp -R "$src" "$dest"; then
    err "复制失败"
    hdiutil detach "$mount_point" -quiet 2>/dev/null || true
    rm -f "$tmpdmg"
    return 1
  fi

  xattr -dr com.apple.quarantine "$dest" 2>/dev/null || true

  hdiutil detach "$mount_point" -quiet 2>/dev/null || true
  rm -f "$tmpdmg"

  ok "安装完成：${dest}"
  printf '%s' "$dest"
}

# ---------- 卸载 ----------
uninstall_app() {
  local found=0 p
  for p in "/Applications/${APP_BUNDLE}" "${HOME}/Applications/${APP_BUNDLE}"; do
    if [ -d "$p" ]; then
      step "删除 ${p}"
      rm -rf "$p" && ok "已删除" || err "删除失败，可能需要 sudo"
      found=1
    fi
  done
  [ "$found" = "0" ] && warn "未找到已安装的 ${APP_BUNDLE}"
  info "实例与配置数据未被删除（位于 ~/Library/Application Support/com.mcweather.launcher）"
}

# ---------- 诊断 ----------
diagnose() {
  step "系统信息"
  printf 'macOS      : %s\n' "$(sw_vers -productVersion 2>/dev/null)"
  printf '机型       : %s\n' "$(sysctl -n hw.model 2>/dev/null)"
  printf 'CPU 架构   : %s（硬件 %s）\n' "$(uname -m)" "$ARCH_HW"

  step "应用位置"
  local app
  if app="$(find_app)"; then
    printf '路径       : %s\n' "$app"
    [ -f "$app/Contents/Info.plist" ] && printf '版本       : %s\n' "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist" 2>/dev/null)"
    printf '隔离属性   : %s\n' "$(xattr "$app" 2>/dev/null | grep quarantine || echo '无')"
    printf '架构       : %s\n' "$(lipo -archs "$app/Contents/MacOS/"* 2>/dev/null | head -1)"
    echo
    codesign -dv --verbose=2 "$app" 2>&1 | sed 's/^/  /'
    echo
    spctl -a -vv "$app" 2>&1 | sed 's/^/  /'
  else
    err "未找到 ${APP_BUNDLE}，可用 --install 安装"
  fi

  step "常用路径"
  printf '实例数据   : %s\n' "$HOME/Library/Application Support/com.mcweather.launcher"
  printf '日志目录   : %s\n' "$LOG_DIR"
}

# ---------- 主流程 ----------
usage() {
  sed -n '3,14p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

main() {
  local action="${1:-launch}"
  detect_arch
  check_macos

  case "$action" in
    -h|--help|help)
      usage
      exit 0
      ;;
    --diag|diag)
      diagnose
      pause_exit 0
      ;;
    --uninstall|uninstall)
      uninstall_app
      pause_exit 0
      ;;
    --fix|fix)
      local app
      if app="$(find_app)"; then
        fix_quarantine "$app"
        pause_exit $?
      else
        err "未找到 ${APP_BUNDLE}"
        pause_exit 1
      fi
      ;;
    --install|install)
      local installed
      if installed="$(install_app)"; then
        step "尝试启动"
        fix_quarantine "$installed" || true
        launch_app "$installed" no
      fi
      pause_exit $?
      ;;
    --log|log)
      local app
      if app="$(find_app)"; then
        fix_quarantine "$app" || true
        launch_app "$app" yes
      else
        err "未找到 ${APP_BUNDLE}，先运行 --install"
      fi
      pause_exit 0
      ;;
    launch|"")
      local app
      if app="$(find_app)"; then
        info "找到应用：${app}"
        fix_quarantine "$app" || true
        launch_app "$app" no
        # 等待 2 秒确认进程存在
        sleep 2
        if pgrep -f "${APP_BUNDLE}/Contents/MacOS" >/dev/null 2>&1; then
          ok "进程已运行"
        else
          warn "进程未检测到，可能被系统拦截。可运行 --log 查看输出，或加 --diag 诊断"
        fi
      else
        err "未找到 ${APP_BUNDLE}"
        info "运行下面命令自动下载安装："
        printf '    %s --install\n' "${BASH_SOURCE[0]}"
        pause_exit 1
      fi
      pause_exit 0
      ;;
    *)
      err "未知参数：${action}"
      usage
      pause_exit 2
      ;;
  esac
}

main "$@"
