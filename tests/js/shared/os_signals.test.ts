import test from "vael:test";
import assert from "vael:assert";
import { UNIX, WINDOWS } from "vael:os";
import * as osSignals from "vael:os/signals";
import { SIGNALS, off, on, once, send, waitFor } from "vael:os/signals";
import { current as currentProcess } from "vael:os/proc";

test("vael:os/signals registry, list, and module namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/signals"));
    assert.ok(!list.includes("os/signals"));

    const registry = Vael.getBuiltInModule("vael:os/signals");
    const dynamic = await import("vael:os/signals");
    const alias = await import("VAEL:os/signals");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(osSignals), false);
    assert.ok(osSignals !== registry);
    assert.strictEquals(dynamic, osSignals);
    assert.strictEquals(alias, osSignals);
    assert.ok(!("default" in osSignals));

    assert.equals(Object.keys(osSignals).sort(), [
        "SIGNALS",
        "off",
        "on",
        "once",
        "raise",
        "send",
        "waitFor",
    ]);
    assert.strictEquals(SIGNALS, registry.SIGNALS);
    assert.strictEquals(on, registry.on);
    assert.strictEquals(once, registry.once);
    assert.strictEquals(off, registry.off);
    assert.strictEquals(waitFor, registry.waitFor);
    assert.strictEquals(send, registry.send);

    assert.strictEquals(Object.getPrototypeOf(SIGNALS), null);
    assert.strictEquals(Object.isFrozen(SIGNALS), true);
    assert.strictEquals(typeof SIGNALS.SIGINT, "number");
    assert.strictEquals(typeof SIGNALS.SIGTERM, "number");
    assert.strictEquals(typeof SIGNALS.SIGKILL, "number");
    if (UNIX) {
        assert.strictEquals(typeof SIGNALS.SIGUSR1, "number");
        assert.strictEquals(typeof SIGNALS.SIGUSR2, "number");
        assert.strictEquals(typeof SIGNALS.SIGSTOP, "number");
    }
    if (WINDOWS) {
        assert.strictEquals(typeof SIGNALS.SIGBREAK, "number");
    }
});

test("vael:os/signals waitFor timeout and input validation work on all platforms", async () => {
    const timeoutSig = UNIX ? "SIGALRM" : "SIGINT";
    let caught: (Error & { code?: string }) | null = null;
    try {
        await waitFor(timeoutSig, { timeout: 25 });
    } catch (err) {
        caught = err as Error & { code?: string };
    }
    assert.ok(caught instanceof Error);
    assert.strictEquals(caught.code, "VAEL_OS_SIGNAL_TIMEOUT");
    assert.strictEquals(Object.prototype.propertyIsEnumerable.call(caught, "code"), true);

    assert.throws(() => {
        on("SIGKILL", () => {});
    }, RangeError);
    if (UNIX) {
        assert.throws(() => {
            on("SIGSTOP", () => {});
        }, RangeError);
        assert.throws(() => {
            once("SIGSTOP", () => {});
        }, RangeError);
        await assert.rejects(() => waitFor("SIGSTOP"), RangeError);
    }
    assert.throws(() => {
        on("SIG_DOES_NOT_EXIST" as never, () => {});
    }, TypeError);
    assert.throws(() => {
        on("SIGINT", 123 as never);
    }, TypeError);
    assert.throws(() => {
        off("SIG_DOES_NOT_EXIST" as never, () => {});
    }, TypeError);
    assert.strictEquals(off("SIGINT", () => {}), false);

    await assert.rejects(() => waitFor("SIGINT", { timeout: 0 }), RangeError);
    await assert.rejects(() => waitFor("SIGINT", { timeout: 86_400_001 }), RangeError);
    await assert.rejects(() => waitFor("SIGINT", { timeout: 1.5 }), RangeError);
    await assert.rejects(() => waitFor("SIGINT", { timeout: "25" as never }), TypeError);
    await assert.rejects(() => waitFor("SIGINT", [] as never), TypeError);
    await assert.rejects(() => waitFor("SIGINT", new Proxy({}, {}) as never), TypeError);
    await assert.rejects(() => waitFor("SIGINT", (() => {}) as never), TypeError);
    await assert.rejects(
        () => waitFor("SIGINT", { get timeout() { return 10; } } as never),
        TypeError,
    );
    await assert.rejects(() => waitFor("SIGKILL"), RangeError);

    assert.throws(() => {
        send(0);
    }, RangeError);
    assert.throws(() => {
        send(-1);
    }, RangeError);
    assert.throws(() => {
        send(1.5);
    }, RangeError);
    assert.throws(() => {
        send("1" as never);
    }, TypeError);
    assert.throws(() => {
        send(currentProcess().pid, "SIG_DOES_NOT_EXIST" as never);
    }, TypeError);
    assert.throws(() => {
        send(currentProcess().pid, -1);
    }, RangeError);

    send(currentProcess().pid, 0);
});

if (UNIX) {
    test("vael:os/signals delivers SIGUSR1 and SIGUSR2 via on, once, off, and waitFor", async () => {
        const pid = currentProcess().pid;
        const received: string[] = [];

        const handler = (sig: osSignals.SignalName): void => {
            received.push(sig);
        };
        const sub = on("SIGUSR1", handler);
        assert.strictEquals(Object.getPrototypeOf(sub), null);
        assert.strictEquals(Object.isFrozen(sub), true);
        assert.strictEquals(sub.signal, "SIGUSR1");

        const waiter = waitFor("SIGUSR1", { timeout: 2000 });
        send(pid, "SIGUSR1");
        const waited = await waiter;
        assert.strictEquals(waited, "SIGUSR1");

        // Allow the `on` stream pump to deliver the matching callback turn.
        for (let i = 0; i < 10 && received.length === 0; i += 1) {
            await Promise.resolve();
        }
        assert.equals(received, ["SIGUSR1"]);

        assert.strictEquals(off("SIGUSR1", handler), true);
        assert.strictEquals(off("SIGUSR1", handler), false);
        sub.dispose();

        // `once` fires at most once and supports Symbol.dispose.
        let onceCount = 0;
        const onceSub = once("SIGUSR2", () => {
            onceCount += 1;
        });
        const onceWait = waitFor("SIGUSR2", { timeout: 2000 });
        send(pid, "SIGUSR2");
        assert.strictEquals(await onceWait, "SIGUSR2");
        for (let i = 0; i < 10 && onceCount === 0; i += 1) {
            await Promise.resolve();
        }
        assert.strictEquals(onceCount, 1);

        // Sending SIGUSR2 again while another waiter catches it must not re-fire `once`.
        const onceWait2 = waitFor("SIGUSR2", { timeout: 2000 });
        send(pid, "SIGUSR2");
        assert.strictEquals(await onceWait2, "SIGUSR2");
        assert.strictEquals(onceCount, 1);
        onceSub[Symbol.dispose]();
    });
}
