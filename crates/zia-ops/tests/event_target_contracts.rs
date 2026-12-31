//! Small spec-derived contracts; these are not the official WPT suite.
use zia_core::Runtime;
use zia_ops::install_core;

fn contract(source: &str) {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime.eval_script(source).expect("web contract failed");
}

#[test]
fn event_listener_lifecycle() {
    contract(
        r#"
        const eq = (a, b) => { if (a !== b) throw new Error("event mismatch: " + a); };
        const target = new EventTarget();
        const events = [];
        const removed = () => events.push("removed");
        const late = () => events.push("late");
        const first = function(event) {
            eq(this, target);
            eq(event.target, target);
            eq(event.currentTarget, target);
            eq(event.eventPhase, Event.AT_TARGET);
            eq(event.composedPath()[0], target);
            target.removeEventListener("x", removed);
            target.addEventListener("x", late);
            events.push("first");
        };
        target.addEventListener("x", first, {once:true});
        target.addEventListener("x", first);
        target.addEventListener("x", removed);
        const obj = {handleEvent(event) {
            eq(this, obj);
            eq(event.detail, 7);
            events.push("object");
            event.preventDefault();
        }};
        target.addEventListener("x", obj);
        target.addEventListener("x", () => events.push("capture"), true);
        const e = new CustomEvent("x", {detail:7, cancelable:true});
        eq(target.dispatchEvent(e), false);
        eq(events.join(","), "capture,first,object");
        eq(e.currentTarget, null);
        eq(e.eventPhase, Event.NONE);
        eq(e.composedPath().length, 0);
        eq(e.defaultPrevented, true);
        target.dispatchEvent(e);
        eq(events.join(","), "capture,first,object,capture,object,late");
        const p = new Event("passive", {cancelable:true});
        target.addEventListener("passive", event => event.preventDefault(), {passive:true});
        eq(target.dispatchEvent(p), true);
        const nested = new Event("nested");
        target.addEventListener("nested", () => {
            let threw = false;
            try { target.dispatchEvent(nested); } catch (error) { threw = error.name === "InvalidStateError"; }
            if (!threw) events.push("bad nested dispatch");
            nested.stopImmediatePropagation();
        });
        target.addEventListener("nested", () => events.push("bad immediate"));
        target.dispatchEvent(nested);
        eq(events.includes("bad nested dispatch"), false);
        eq(events.includes("bad immediate"), false);
        "#,
    );
}

#[test]
fn abort_signal_event_target_contract() {
    contract(
        r#"
        const c = new AbortController();
        const target = new EventTarget();
        let count = 0;
        let sawAbort = false;
        if (!(c.signal instanceof EventTarget)) throw new Error("AbortSignal prototype");
        c.signal.onabort = event => {
            sawAbort = event instanceof Event && event.target === c.signal &&
                event.currentTarget === c.signal && c.signal.aborted && event.isTrusted;
            event.stopImmediatePropagation();
        };
        target.addEventListener("x", () => count++, {signal:c.signal});
        c.signal.dispatchEvent(new Event("abort"));
        target.dispatchEvent(new Event("x"));
        if (count !== 1 || c.signal.aborted) throw new Error("synthetic abort");
        c.abort("reason");
        target.dispatchEvent(new Event("x"));
        if (count !== 1 || !sawAbort || c.signal.reason !== "reason")
            throw new Error("abort algorithm or event");
        target.addEventListener("x", () => count++, {signal:c.signal});
        target.dispatchEvent(new Event("x"));
        if (count !== 1) throw new Error("already aborted");
        "#,
    );
}

#[test]
fn event_fast_path_preserves_dispatch_rules() {
    contract(
        r#"
        const t = new EventTarget();
        let log = "";
        const late = () => { log += "late"; };
        t.addEventListener("x", () => {
            log += "first";
            t.addEventListener("x", late);
        }, {once:true});
        t.dispatchEvent(new Event("x"));
        if (log !== "first") throw new Error("new listener in current phase");
        t.dispatchEvent(new Event("x"));
        if (log !== "firstlate") throw new Error("late listener on next dispatch");
        const c = new EventTarget();
        c.addEventListener("x", () => {
            log += "capture";
            c.addEventListener("x", () => { log += "bubble"; });
        }, {capture:true, once:true});
        c.dispatchEvent(new Event("x"));
        if (log !== "firstlatecapturebubble") throw new Error("capture phase visibility");
        const a = new AbortController();
        const b = new EventTarget();
        const fn = () => { log += "bad"; };
        b.addEventListener("x", fn, {signal:a.signal});
        b.removeEventListener("x", fn);
        a.abort();
        b.dispatchEvent(new Event("x"));
        if (log !== "firstlatecapturebubble") throw new Error("removed signal listener");
        "#,
    );
}

#[test]
fn listener_list_mutation_and_signal_cleanup() {
    contract(
        r#"
        const t = new EventTarget();
        let log = "";
        const second = () => { log += "second"; };
        const third = () => { log += "third"; };
        const late = () => { log += "late"; };
        t.addEventListener("x", () => {
            log += "first";
            t.removeEventListener("x", second);
            t.removeEventListener("x", third);
            t.addEventListener("x", late);
        }, {once:true});
        t.addEventListener("x", second);
        t.addEventListener("x", third);
        t.dispatchEvent(new Event("x"));
        if (log !== "first") throw new Error("snapshot after listener removal");
        t.dispatchEvent(new Event("x"));
        if (log !== "firstlate") throw new Error("remaining listener");
        t.removeEventListener("x", late);
        t.dispatchEvent(new Event("x"));
        if (log !== "firstlate") throw new Error("empty listener list");
        const c = new AbortController();
        t.addEventListener("x", second, {signal:c.signal});
        t.addEventListener("x", third);
        c.abort("stop");
        t.dispatchEvent(new Event("x"));
        if (log !== "firstlatethird") throw new Error("signal removes one entry");
        t.removeEventListener("x", third);
        const capture = () => { log += "capture"; };
        t.addEventListener("x", capture, true);
        t.addEventListener("x", capture);
        t.removeEventListener("x", capture, true);
        t.dispatchEvent(new Event("x"));
        if (log !== "firstlatethirdcapture") throw new Error("capture identity");
        "#,
    );
}
