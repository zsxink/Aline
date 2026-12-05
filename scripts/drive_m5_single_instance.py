#!/usr/bin/env python3
"""M5 任务 7.2 真窗驱动：macOS 单实例竞选、热转交与无法确认保护。

在隔离 HOME 下用真实二进制驱动多进程生命周期，逐项核对：

1. 冷启动竞选：两个进程同时用同一 HOME 打开同一文件；恰一个进程存活，
   只有一个窗口与一个该文件标签（唯一可写会话），转交进程退出 0；
   锁文件只有主实例一个写者，文档磁盘字节不变；
2. 热转交：主实例运行中，第二进程打开另一文件；第二进程退出 0，主实例
   仍是单窗口并新增一个标签；
3. 重复投递：两个独立进程同时转交同一已打开文件，仍只有一个窗口、一个
   该文件标签，不生成可写副本；
4. 遗留端点：SIGKILL 主实例后套接字文件遗留；同 HOME 重启的新进程取得
   锁、清理遗留端点并正常出窗，随后空参数转交可被新实例确认；
5. 超时/无法确认：外部进程独占 instance.lock 且不监听；启动二进制在连接
   期限内退出 1 并输出「无法确认已运行的 Aline 实例，未接管。」，不创建
   套接字；释放锁后可正常成为主实例；
6. 权限拒绝：应用支持目录不可写；启动二进制退出 1 并输出「没有权限连接
   已运行的 Aline 实例。」，不创建实例目录与套接字；
7. 全程核对主实例窗口数与 instance.lock 的写者数，任何阶段存活主实例
   不超过一个。

事实取自真实窗口的无障碍节点（标签名称、窗口帧）、窗口列表、进程退出码、
stderr、磁盘文件与锁文件持有者；动作只经过真实二进制参数与 cua-driver。
运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
退出码 0 表示所有可执行检查通过。
"""

from __future__ import annotations

import fcntl
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    STARTUP_TIMEOUT,
    Driver as WindowDriver,
    DriverError,
    real_cua_socket,
    sha256,
    wait_process,
)
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, wait_window  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5single"
SOCKET_ENV = "ALINE_CUA_SOCKET"
SUPPORT_RELATIVE = Path("Library") / "Application Support"
STORE_NAME = "Aline"
UNCONFIRMED = "无法确认已运行的 Aline 实例，未接管。"
PERMISSION = "没有权限连接已运行的 Aline 实例。"


def now():
    return time.time()


def prepare_home(home):
    """建立应用支持目录并收紧权限；返回实例端点目录。"""
    store = home / SUPPORT_RELATIVE / STORE_NAME
    store.mkdir(parents=True, exist_ok=True)
    os.chmod(store, 0o700)
    return store


def socket_mode(store):
    return os.stat(store / "instance.sock").st_mode & 0o777


def lock_writers(path):
    """返回当前打开 instance.lock 的进程号列表（lsof 视角）。"""
    result = subprocess.run(
        ["lsof", "-n", "-Fp", str(path)],
        capture_output=True,
        text=True,
        timeout=20,
    )
    return sorted({int(line[1:]) for line in result.stdout.splitlines()
                   if line.startswith("p")})


class AppProcess:
    """一段真实进程生命周期；HOME 与端点目录由调用方准备。"""

    def __init__(self, evidence, home, tag, args=(), cwd=None):
        self.evidence = evidence
        self.home = home
        self.tag = tag
        self.args = [str(argument) for argument in args]
        self.cwd = cwd
        self.process = None
        self.stdout = None
        self.stderr = None

    def launch(self):
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env[SOCKET_ENV] = os.environ.get(SOCKET_ENV, "")
        self.stdout = open(self.evidence / f"app-{self.tag}.stdout.log",
                           "w", encoding="utf-8")
        self.stderr = open(self.evidence / f"app-{self.tag}.stderr.log",
                           "w", encoding="utf-8")
        self.process = subprocess.Popen(
            [str(BINARY), *self.args],
            cwd=None if self.cwd is None else str(self.cwd),
            env=env,
            stdout=self.stdout,
            stderr=self.stderr,
        )
        return self

    @property
    def pid(self):
        if self.process is None:
            raise DriverError(f"{self.tag}：进程尚未启动")
        return self.process.pid

    def alive(self):
        return self.process is not None and self.process.poll() is None

    def wait_exit(self, timeout=25.0):
        if self.process is None:
            raise DriverError(f"{self.tag}：进程尚未启动")
        try:
            return self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired as error:
            raise DriverError(f"{self.tag}：等待进程退出超时") from error

    def stderr_text(self):
        return _read_text(self.evidence / f"app-{self.tag}.stderr.log")

    def stdout_text(self):
        return _read_text(self.evidence / f"app-{self.tag}.stdout.log")

    def kill(self):
        if self.process is not None and self.process.poll() is None:
            self.process.kill()
        if self.process is not None:
            self.process.wait(timeout=10)

    def dispose(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            if not wait_process(self.process.pid, 8.0):
                self.process.kill()
                wait_process(self.process.pid, 5.0)
        for handle in (self.stdout, self.stderr):
            if handle is not None:
                handle.close()
        write_json(self.evidence / f"process-{self.tag}.json", {
            "pid": None if self.process is None else self.process.pid,
            "exit_code": None if self.process is None else self.process.poll(),
            "home": display_path(self.home),
            "args": self.args,
            "stdout": display_path(self.evidence / f"app-{self.tag}.stdout.log"),
            "stderr": display_path(self.evidence / f"app-{self.tag}.stderr.log"),
        })


def _read_text(path):
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except FileNotFoundError:
        return ""


class InstanceDriver(WindowDriver):
    """在共享窗口驱动上增加按无障碍名称读取标签的能力。"""

    def __init__(self, evidence):
        super().__init__(evidence, Path("/nonexistent-ocr"))
        self.cua = Cua(evidence)

    def attach(self, pid):
        self.pid = pid

    def main_window(self, timeout=STARTUP_TIMEOUT):
        return wait_window(
            self.cua,
            self.pid,
            lambda window: window.get("is_on_screen")
            and (window.get("bounds") or {}).get("width", 0) > 400,
            timeout,
        )

    def tab_labels(self, window_id, note="读取标签"):
        state = self.cua.json("get_window_state", {
            "pid": self.pid,
            "window_id": window_id,
            "session": SESSION,
            "max_elements": 600,
            "include_screenshot": False,
            "tree_format": "elements",
        }, note)
        return [
            element.get("label") or ""
            for element in state.get("elements") or []
            if element.get("role") == "AXRadioButton"
            and " — " in (element.get("label") or "")
        ]

    def wait_tab_count(self, window_id, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.tab_labels(window_id, f"等待标签数 {count}")
            if len(seen) == count:
                return seen
            time.sleep(0.3)
        raise DriverError(
            f"标签数仍为 {len(seen)}，期望 {count}："
            + str([label.split(" — ")[0] for label in seen]))

    def wait_tab_contains(self, window_id, needle, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.tab_labels(window_id, f"等待标签包含 {needle}")
            matches = [label for label in seen if needle in label]
            if len(matches) == 1 and len(seen) == count:
                return seen
            time.sleep(0.3)
        raise DriverError(
            f"标签仍不含 {needle!r} 或数量不符（{count}）：{seen}")


def wait_one_exits(first, second, timeout=20.0):
    """等待竞选双方恰有一方退出；返回（存活方, 退出方）。"""
    deadline = now() + timeout
    while now() < deadline:
        first_alive = first.alive()
        second_alive = second.alive()
        if first_alive != second_alive:
            survivor, loser = (first, second) if first_alive else (second, first)
            return survivor, loser
        if not first_alive and not second_alive:
            raise DriverError("冷启动竞选双方都已退出，没有主实例")
        time.sleep(0.2)
    raise DriverError("冷启动竞选超时：两个进程都保持运行")


def check_single_writable_session(driver, store, survivor_pid, record, prefix):
    writers = lock_writers(store / "instance.lock")
    record(f"{prefix}_lock_has_one_writer", writers == [survivor_pid],
           f"锁写者为 {writers}，期望 [{survivor_pid}]")


def cold_start_phase(base, evidence, record):
    home = base / "home-cold"
    store = prepare_home(home)
    fixture = base / "fixture"
    fixture.mkdir(parents=True, exist_ok=True)
    race = fixture / "race.md"
    race.write_text("# 冷启动\n\n竞选基线。\n", encoding="utf-8")
    baseline = race.read_bytes()

    driver = InstanceDriver(evidence)
    first = AppProcess(evidence, home, "cold-a", [race]).launch()
    second = AppProcess(evidence, home, "cold-b", [race]).launch()
    try:
        survivor, loser = wait_one_exits(first, second)
        loser_code = loser.wait_exit(10.0)
        record("cold_start_exactly_one_primary",
               survivor.alive() and loser_code == 0 and not loser.stderr_text().strip(),
               f"存活进程 {survivor.pid}，退出进程 {loser.pid} 状态 {loser_code}，"
               f"stderr {loser.stderr_text()!r}")

        driver.attach(survivor.pid)
        main = driver.main_window()
        main_id = main["window_id"]
        driver.wait_window_count(1)
        labels = driver.wait_tab_contains(main_id, "race.md", 1)
        record("cold_start_single_window_single_tab",
               len(driver.doc_windows()) == 1 and len(labels) == 1,
               f"窗口 {driver.titles()}，标签 {labels}")

        check_single_writable_session(driver, store, survivor.pid, record, "cold_start")
        record("cold_start_endpoint_permissions",
               socket_mode(store) == 0o600
               and (os.stat(store).st_mode & 0o777) == 0o700,
               f"套接字 {oct(socket_mode(store))}，目录 "
               f"{oct(os.stat(store).st_mode & 0o777)}")
        record("cold_start_document_unchanged", race.read_bytes() == baseline,
               "冷启动竞选后文档字节必须保持基线")
        write_json(evidence / "cold-start.json", {
            "survivor": survivor.pid,
            "loser": loser.pid,
            "windows": driver.titles(),
            "tabs": labels,
            "lock_writers": lock_writers(store / "instance.lock"),
        })

        hot_handoff_phase(evidence, home, store, fixture, driver, main_id,
                          survivor, record)
        stale_endpoint_phase(evidence, home, store, fixture, survivor,
                             main_id, record)
    finally:
        first.dispose()
        second.dispose()


def hot_handoff_phase(evidence, home, store, fixture, driver, main_id,
                      primary, record):
    hot = fixture / "hot.md"
    hot.write_text("# 热转交\n\n第二进程转交。\n", encoding="utf-8")

    forwarder = AppProcess(evidence, home, "hot-forward", [hot]).launch()
    code = forwarder.wait_exit(20.0)
    record("hot_handoff_exits_zero",
           code == 0 and not forwarder.stderr_text().strip(),
           f"转交进程退出 {code}，stderr {forwarder.stderr_text()!r}")
    labels = driver.wait_tab_contains(main_id, "hot.md", 2)
    record("hot_handoff_single_window_two_tabs",
           len(driver.doc_windows()) == 1 and len(labels) == 2,
           f"窗口 {driver.titles()}，标签 {labels}")
    check_single_writable_session(driver, store, primary.pid, record, "hot_handoff")

    # 重复投递：两个独立进程同时转交已打开的同一文件（相对路径，调用方目录）。
    retry_a = AppProcess(evidence, home, "duplicate-a", ["hot.md"],
                         cwd=fixture).launch()
    retry_b = AppProcess(evidence, home, "duplicate-b", ["hot.md"],
                         cwd=fixture).launch()
    try:
        codes = [retry_a.wait_exit(20.0), retry_b.wait_exit(20.0)]
        stderrs = [retry_a.stderr_text(), retry_b.stderr_text()]
        record("duplicate_delivery_both_confirmed",
               codes == [0, 0] and not any(text.strip() for text in stderrs),
               f"两次退出 {codes}，stderr {stderrs!r}")
        labels = driver.wait_tab_contains(main_id, "hot.md", 2)
        record("duplicate_delivery_no_extra_writable_copy",
               len(driver.doc_windows()) == 1 and len(labels) == 2,
               f"窗口 {driver.titles()}，标签 {labels}")
        check_single_writable_session(driver, store, primary.pid, record,
                                      "duplicate_delivery")
    finally:
        retry_a.dispose()
        retry_b.dispose()


def stale_endpoint_phase(evidence, home, store, fixture, primary, main_id,
                         record):
    socket_path = store / "instance.sock"
    old_inode = os.stat(socket_path).st_ino
    primary.kill()
    record("stale_endpoint_socket_remains_after_kill",
           socket_path.exists(),
           "SIGKILL 后套接字文件应继续存在，等待下一次接管清理")

    stale = fixture / "stale.md"
    stale.write_text("# 遗留端点\n\n接管后打开。\n", encoding="utf-8")
    takeover = AppProcess(evidence, home, "stale-takeover", [stale]).launch()
    driver = InstanceDriver(evidence)
    try:
        driver.attach(takeover.pid)
        main = driver.main_window()
        takeover_id = main["window_id"]
        driver.wait_window_count(1)
        labels = driver.wait_tab_contains(takeover_id, "stale.md", 1)
        new_inode = os.stat(socket_path).st_ino
        record("stale_endpoint_takeover_serves_new_window",
               takeover.pid != primary.pid and socket_path.exists()
               and len(driver.doc_windows()) == 1 and len(labels) == 1,
               f"旧进程 {primary.pid}，新进程 {takeover.pid}，"
               f"窗口 {driver.titles()}，标签 {labels}，inode {old_inode}→{new_inode}")
        check_single_writable_session(driver, store, takeover.pid, record,
                                      "stale_endpoint")

        activate = AppProcess(evidence, home, "stale-activate", []).launch()
        try:
            code = activate.wait_exit(20.0)
            record("stale_endpoint_answers_activation",
                   code == 0 and not activate.stderr_text().strip()
                   and len(driver.doc_windows()) == 1,
                   f"空参数转交退出 {code}，stderr {activate.stderr_text()!r}，"
                   f"窗口 {driver.titles()}")
        finally:
            activate.dispose()
    finally:
        takeover.dispose()


def unconfirmed_phase(base, evidence, record):
    home = base / "home-unconfirmed"
    store = prepare_home(home)
    lock_path = store / "instance.lock"
    lock_handle = open(lock_path, "a+b")
    fcntl.flock(lock_handle.fileno(), fcntl.LOCK_EX)
    try:
        app = AppProcess(evidence, home, "unconfirmed", []).launch()
        try:
            code = app.wait_exit(25.0)
            stderr = app.stderr_text()
            record("unconfirmed_refuses_takeover",
                   code == 1 and UNCONFIRMED in stderr
                   and not (store / "instance.sock").exists(),
                   f"退出 {code}，stderr {stderr!r}，套接字存在="
                   f"{(store / 'instance.sock').exists()}")
            record("unconfirmed_keeps_existing_lock",
                   lock_writers(lock_path) == [os.getpid()],
                   f"锁写者 {lock_writers(lock_path)}，期望驱动进程 {os.getpid()}")
        finally:
            app.dispose()
    finally:
        fcntl.flock(lock_handle.fileno(), fcntl.LOCK_UN)
        lock_handle.close()

    recovered = AppProcess(evidence, home, "unconfirmed-recovered", []).launch()
    driver = InstanceDriver(evidence)
    try:
        driver.attach(recovered.pid)
        driver.main_window()
        driver.wait_window_count(1)
        record("unconfirmed_release_allows_new_primary",
               len(driver.doc_windows()) == 1,
               f"释放锁后窗口 {driver.titles()}")
    finally:
        recovered.dispose()


def permission_phase(base, evidence, record):
    home = base / "home-permission"
    support = home / SUPPORT_RELATIVE
    support.mkdir(parents=True, exist_ok=True)
    os.chmod(support, 0o500)
    try:
        app = AppProcess(evidence, home, "permission", []).launch()
        try:
            code = app.wait_exit(25.0)
            stderr = app.stderr_text()
            store = support / STORE_NAME
            record("permission_refuses_takeover",
                   code == 1 and PERMISSION in stderr
                   and not store.exists()
                   and not (store / "instance.sock").exists(),
                   f"退出 {code}，stderr {stderr!r}，实例目录存在={store.exists()}")
        finally:
            app.dispose()
    finally:
        os.chmod(support, 0o700)


def main():
    evidence = output_directory(CHECK_NAME)
    # macOS 域套接字只接受短路径；临时 HOME 放在短 /tmp 下。HOME 必须解析
    # 真实路径：主题安装根逐级 O_NOFOLLOW 打开，/tmp → private/tmp 符号
    # 链接会让主题扫描失败（同 5.4 驱动裁决）；前缀相应缩短，解析后所有
    # 实例套接字仍低于 100 字节上限。
    base = Path(tempfile.mkdtemp(prefix="aline-m5s-", dir="/tmp")).resolve()
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    if not BINARY.is_file():
        raise DriverError("缺少 target/debug/aline；先运行 cargo build --bin aline")
    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "work": display_path(base),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
    })
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    try:
        cold_start_phase(base, evidence, record)
        unconfirmed_phase(base, evidence, record)
        permission_phase(base, evidence, record)
        summary = ["M5 任务 7.2 真窗取证：可执行检查全部通过", ""]
        summary += [f"- {check['name']}: {check['detail']}" for check in checks]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 0
    except (DriverError, CuaError) as error:
        write_text(evidence / "failure.txt", str(error))
        write_json(evidence / "checks.json", checks)
        print(f"失败：{error}", file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
