#!/usr/bin/env python3
'''M4 内置主题预览 PNG 生成与取证（任务 5.1），使用 cua-driver 驱动真实 aline 窗口。

被测事实（THEME-01～09、TH-04）：五家族 × 亮/暗/护眼共 15 套内置主题各需要一张真实
静态 PNG 预览。预览取自真实 aline 窗口按同一 Markdown 夹具
（scripts/fixtures/m4-theme-previews/主题预览.md）渲染的内容区，经 cmd-alt-a 推进应用外观
逐一截取，并以 stderr 的 m4-app-appearance 记录核对每张图对应的组合与 palette_bg。

要点：
- 微信拼音等输入法会吞掉 Option 组合键，抓取期间把输入源切到 com.apple.keylayout.ABC，
  结束后无论成败都恢复原输入源。
- 每次截图前发送 Escape，避免标题处于编辑态；指针不悬停在正文，避免出现悬浮按钮。
- 产物写入 crates/aline-ui/resources/themes/<家族>/previews/<模式>.png，证据目录保留副本、
  appearance.txt、manifest.json（尺寸、字节数、SHA-256）、app.stderr。
- 预览预算与 crates/aline-ui/src/theme_import.rs 的 PREVIEW_LIMIT 一致：
  <=8 MiB、<=2048x2048、单帧。

用法：drive_m4_theme_previews.py --evidence <证据目录> [--output <主题资源根目录>] [--dry-run]
--dry-run 只截图到证据目录，不覆盖仓库内的 PNG。
'''
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))

from evidence_paths import write_json, write_text  # noqa: E402
from validation_output import require_validation_path  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
APP_BINARY = ROOT / 'target' / 'debug' / 'aline'
FIXTURE = ROOT / 'scripts' / 'fixtures' / 'm4-theme-previews' / '主题预览.md'
THEMES = ROOT / 'crates' / 'aline-ui' / 'resources' / 'themes'
SESSION = 'm4prev'
ABC = 'com.apple.keylayout.ABC'
FAMILIES = ('Aline', 'GitHub', 'Notion', 'Vue', 'Feishu')
MODES = ('Light', 'Dark', 'Sepia')
APPEARANCES = [(f, m) for f in FAMILIES for m in MODES]
MAX_BYTES = 8 * 1024 * 1024
MAX_SIDE = 2048
WINDOW_FRAME = {'x': 80, 'y': 40, 'width': 960, 'height': 832}
# 按窗口逻辑尺寸裁去工具栏、标签、状态栏与外缘，避开滚动条。
CROP_TOP, CROP_BOTTOM, CROP_SIDE = 76, 35, 18

INPUT_SWIFT = '''import Carbon
import Foundation
func sid(_ s: TISInputSource) -> String {
    guard let p = TISGetInputSourceProperty(s, kTISPropertyInputSourceID) else { return "?" }
    return Unmanaged<CFString>.fromOpaque(p).takeUnretainedValue() as String
}
let cur = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
let target = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ""
if target.isEmpty { print(sid(cur)); exit(0) }
let filter = [kTISPropertyInputSourceID as String: target] as CFDictionary
guard let ref = TISCreateInputSourceList(filter, false) else { print("no-list"); exit(1) }
let list = ref.takeRetainedValue() as! [TISInputSource]
guard let first = list.first else { print("not-found"); exit(1) }
TISSelectInputSource(first)
print(sid(TISCopyCurrentKeyboardInputSource().takeRetainedValue()))
'''


class DriverError(RuntimeError):
    pass


class Cua:
    def __init__(self, evidence):
        self.evidence = evidence
        self.serial = 0

    def call(self, tool, args, note=''):
        self.serial += 1
        result = subprocess.run(['cua-driver', 'call', tool, json.dumps(args)],
                                text=True, capture_output=True, timeout=120)
        text = result.stdout + result.stderr
        write_text(self.evidence / 'calls' / f'{self.serial:03d}-{tool}.txt',
                   f'# {note}\n# args: {json.dumps(args, ensure_ascii=False)}\n{text}')
        if result.returncode != 0:
            raise DriverError(f'cua-driver {tool} 失败：{text[:400]}')
        return text

    def json(self, tool, args, note=''):
        text = self.call(tool, args, note)
        start = text.find('{')
        try:
            return json.loads(text[start:])
        except (ValueError, json.JSONDecodeError):
            raise DriverError(f'无法解析 {tool} 返回：{text[:400]}')


class InputSource:
    def __init__(self, work):
        self.script = work / 'sel_input.swift'
        self.script.write_text(INPUT_SWIFT)
        self.original = self.run('')

    def run(self, target):
        argv = ['swift', str(self.script)] + ([target] if target else [])
        result = subprocess.run(argv, text=True, capture_output=True, timeout=120)
        if result.returncode != 0:
            raise DriverError('切换输入源失败：' + result.stdout + result.stderr)
        return result.stdout.strip()

    def use_abc(self):
        now = self.run(ABC)
        if now != ABC:
            raise DriverError(f'输入源未切到 ABC：{now}')

    def restore(self):
        if self.original and self.original != ABC:
            self.run(self.original)


def windows(cua, pid):
    return cua.json('list_windows', {'pid': pid}, '列出窗口').get('windows') or []


def wait_window(cua, pid, accept, timeout=15.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for window in windows(cua, pid):
            if accept(window):
                return window
        time.sleep(0.4)
    raise DriverError('等待窗口超时')


def appearance_lines(stderr_path):
    try:
        text = stderr_path.read_text(errors='replace')
    except OSError:
        return []
    return [line for line in text.splitlines() if line.startswith('m4-app-appearance')]


def parse_appearance(line):
    match = re.search(r'theme=(\w+) mode=(\w+) theme_generation=(\d+).*palette_bg=([0-9A-F]{6})', line)
    return match.groups() if match else None


def open_fixture(cua, pid, main_id, document):
    before = {w['window_id'] for w in windows(cua, pid)}
    cua.call('bring_to_front', {'pid': pid, 'window_id': main_id}, '前置主窗口')
    cua.call('hotkey', {'pid': pid, 'window_id': main_id, 'keys': ['cmd', 'o'],
                        'delivery_mode': 'foreground'}, '打开文件面板')
    # 系统打开面板的窗口标题为 Open（中文系统为“打开”），尺寸 0×0 且不在屏幕上；
    # 同进程还有无标题的菜单栏辅助窗口，不能当作面板。
    panel = wait_window(cua, pid, lambda w: w['window_id'] not in before
                        and (w.get('title') or '') in ('Open', '打开'))
    panel_id = panel['window_id']
    cua.call('hotkey', {'pid': pid, 'window_id': panel_id, 'keys': ['cmd', 'shift', 'g'],
                        'delivery_mode': 'foreground'}, '前往文件夹')
    time.sleep(1.0)
    state = cua.json('get_window_state', {
        'pid': pid, 'window_id': panel_id, 'session': SESSION, 'max_elements': 40,
        'include_screenshot': False}, '读取面板')
    tree = state.get('tree_markdown') or ''
    field = re.search(r'\[(\d+)\]\s+AXTextField[^\n]*\[id=PathTextField(?:\s|\])', tree)
    if not field:
        raise DriverError('未找到前往文件夹的路径输入框：' + tree[:600])
    token = f"{state['snapshot_id']}:{field.group(1)}"
    cua.call('set_value', {'pid': pid, 'window_id': panel_id, 'session': SESSION,
                           'element_token': token, 'value': str(document)}, '写入夹具路径')
    time.sleep(0.4)
    for attempt in range(3):
        cua.call('press_key', {'pid': pid, 'window_id': panel_id, 'session': SESSION,
                               'key': 'return', 'delivery_mode': 'foreground'}, f'回车 {attempt + 1}')
        time.sleep(1.2)
        if not any(w['window_id'] == panel_id for w in windows(cua, pid)):
            break
    else:
        raise DriverError('文件面板未关闭')
    if document.name not in {w.get('title') for w in windows(cua, pid)}:
        raise DriverError('窗口标题与夹具文件名不符')


def shoot(cua, pid, window_id, path):
    cua.call('get_window_state', {
        'pid': pid, 'window_id': window_id, 'session': SESSION,
        'include_accessibility_tree': False, 'screenshot_out_file': str(path)}, '截图')
    if not path.is_file():
        raise DriverError('截图未生成：' + str(path))


def crop_preview(raw_path, destination):
    image = Image.open(raw_path).convert('RGB')
    width, height = image.size
    scale = width / WINDOW_FRAME['width']
    side = round(CROP_SIDE * scale)
    crop = image.crop((side, round(CROP_TOP * scale), width - side,
                       height - round(CROP_BOTTOM * scale)))
    if max(crop.size) > MAX_SIDE:
        ratio = MAX_SIDE / float(max(crop.size))
        crop = crop.resize((int(crop.size[0] * ratio), int(crop.size[1] * ratio)), Image.LANCZOS)
    destination.parent.mkdir(parents=True, exist_ok=True)
    crop.save(destination, format='PNG', optimize=True)
    return crop


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def scrollbar_clean(image):
    '''正文区右侧 14 像素列只允许单一颜色：无滚动条、无悬浮按钮。'''
    width, height = image.size
    top = min(420, height // 3)
    colors = {image.getpixel((x, y)) for x in range(width - 14, width)
              for y in range(top, height - 4, 6)}
    return len(colors) == 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence', required=True)
    parser.add_argument('--output', default=str(THEMES))
    parser.add_argument('--dry-run', action='store_true')
    arguments = parser.parse_args()
    evidence = Path(arguments.evidence).resolve()
    output = Path(arguments.output).resolve()
    require_validation_path(evidence)
    for name in ('raw', 'previews', 'calls'):
        (evidence / name).mkdir(parents=True, exist_ok=True)
    if not APP_BINARY.is_file():
        raise DriverError('缺少 target/debug/aline，请先 cargo build -p aline')
    if subprocess.run(['pgrep', '-x', 'aline'], capture_output=True).stdout.strip():
        raise DriverError('已有 aline 进程在运行，请先退出以免截到错误窗口')

    work = Path(tempfile.mkdtemp(prefix='aline-preview-', dir='/tmp'))
    document = work / 'theme-preview.md'
    shutil.copyfile(FIXTURE, document)
    cua = Cua(evidence)
    source = InputSource(work)
    stderr_path = work / 'app.stderr'
    config = work / 'Library/Application Support/Aline'
    config.mkdir(parents=True)
    (config / 'settings.toml').write_text('[general]\nlanguage = "zh-CN"\n[appearance]\nmode = "light"\n')
    (config / 'workspace-preferences.toml').write_text('version = 1\nsidebar_visible = false\n')
    env = dict(os.environ, HOME=str(work), ALINE_M2_EVIDENCE_DIR=str(work), ALINE_M1_READONLY_EVIDENCE_DIR=str(work))
    app = subprocess.Popen([str(APP_BINARY)], cwd=str(ROOT), env=env,
                           stdout=open(work / 'app.stdout', 'wb'), stderr=open(stderr_path, 'wb'),
                           start_new_session=True)
    entries, failures, appearances = [], [], []
    try:
        source.use_abc()
        main_window = wait_window(
            cua, app.pid,
            lambda w: w.get('is_on_screen') and (w.get('bounds') or {}).get('width', 0) > 400, 20.0)
        main_id = main_window['window_id']
        open_fixture(cua, app.pid, main_id, document)
        main_id = wait_window(cua, app.pid, lambda w: w.get('title') == document.name)['window_id']
        cua.call('set_window_frame', {'pid': app.pid, 'window_id': main_id, **WINDOW_FRAME}, '调整窗口大小')
        time.sleep(1.0)
        for index, (family, mode) in enumerate(APPEARANCES):
            if index:
                seen = len(appearance_lines(stderr_path))
                cua.call('hotkey', {'pid': app.pid, 'window_id': main_id, 'keys': ['cmd', 'alt', 'a'],
                                    'delivery_mode': 'foreground'}, f'推进外观 {index}/{len(APPEARANCES)-1}')
                deadline = time.monotonic() + 8.0
                while len(appearance_lines(stderr_path)) == seen and time.monotonic() < deadline:
                    time.sleep(0.2)
            cua.call('press_key', {'pid': app.pid, 'window_id': main_id, 'session': SESSION,
                                   'key': 'escape', 'delivery_mode': 'foreground'}, '退出编辑态')
            time.sleep(1.2)
            lines = appearance_lines(stderr_path)
            parsed = parse_appearance(lines[-1]) if lines else None
            if index == 0:
                # 初始状态不输出日志；回绕一周后由最后一次推进的记录补验并补上 palette_bg。
                parsed = (family, mode, '0', None)
            elif not parsed or (parsed[0], parsed[1]) != (family, mode):
                raise DriverError(f'外观记录与期望 {family}/{mode} 不符：{lines[-1:]}')
            else:
                appearances.append(lines[-1])
            raw = evidence / 'raw' / f'{family.lower()}-{mode.lower()}.png'
            shoot(cua, app.pid, main_id, raw)
            dest = (evidence / 'previews' / f'{family.lower()}-{mode.lower()}.png') if arguments.dry_run \
                else output / family.lower() / 'previews' / f'{mode.lower()}.png'
            crop = crop_preview(raw, dest)
            if not arguments.dry_run:
                shutil.copyfile(dest, evidence / 'previews' / f'{family.lower()}-{mode.lower()}.png')
            entries.append({
                'family': family, 'mode': mode, 'width': crop.size[0], 'height': crop.size[1],
                'bytes': dest.stat().st_size, 'sha256': sha256(dest), 'palette_bg': parsed[3],
                'theme_generation': int(parsed[2]), 'scrollbar_clean': scrollbar_clean(crop)})
            print(f'{family}/{mode}: {crop.size[0]}x{crop.size[1]} {dest.stat().st_size} bytes')
        # 回绕：再推进一次必须回到 Aline/Light，证明起始截图确为该组合。
        seen = len(appearance_lines(stderr_path))
        cua.call('hotkey', {'pid': app.pid, 'window_id': main_id, 'keys': ['cmd', 'alt', 'a'],
                            'delivery_mode': 'foreground'}, '回绕推进外观')
        deadline = time.monotonic() + 8.0
        while len(appearance_lines(stderr_path)) == seen and time.monotonic() < deadline:
            time.sleep(0.2)
        lines = appearance_lines(stderr_path)
        wrapped = parse_appearance(lines[-1]) if len(lines) > seen else None
        if not wrapped or (wrapped[0], wrapped[1]) != APPEARANCES[0]:
            raise DriverError(f'回绕后外观不是 Aline/Light：{lines[-1:]}')
        entries[0]['palette_bg'] = wrapped[3]
        appearances.insert(0, lines[-1])
    finally:
        try:
            source.restore()
        except DriverError as error:
            failures.append('恢复输入源失败：' + str(error))
        if app.poll() is None:
            app.terminate()
            try:
                app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                app.kill()
        for name in ('app.stdout', 'app.stderr'):
            path = work / name
            write_text(evidence / name, path.read_text(errors='replace') if path.is_file() else '')
        write_text(evidence / 'appearance.txt', '\n'.join(appearances) + '\n')
        shutil.rmtree(work, ignore_errors=True)

    if len(entries) != len(APPEARANCES):
        failures.append(f'只生成 {len(entries)} 张，期望 {len(APPEARANCES)} 张')
    if len({e['sha256'] for e in entries}) != len(entries):
        failures.append('存在字节完全相同的预览')
    if len({e['palette_bg'] for e in entries}) != len(entries):
        failures.append('各组合的 palette_bg 并非互不相同')
    if len({(e['width'], e['height']) for e in entries}) != 1:
        failures.append('预览尺寸不一致')
    for e in entries:
        if e['bytes'] > MAX_BYTES or max(e['width'], e['height']) > MAX_SIDE:
            failures.append(f'{e["family"]}/{e["mode"]} 超出预览预算')
        if not e['scrollbar_clean']:
            failures.append(f'{e["family"]}/{e["mode"]} 右侧存在滚动条或悬浮控件')
    write_json(evidence / 'manifest.json', {'entries': entries, 'failures': failures,
                                            'dry_run': arguments.dry_run})
    write_text(evidence / 'sha256.txt',
               ''.join(f'{e["sha256"]}  {e["family"].lower()}-{e["mode"].lower()}.png\n' for e in entries))
    for message in failures:
        print('[失败] ' + message)
    print(f'预览 {len(entries)} 张，失败 {len(failures)} 项')
    return 1 if failures else 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except DriverError as error:
        print('[失败] ' + str(error))
        sys.exit(1)
