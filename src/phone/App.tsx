import { useCallback, useEffect, useState } from "react";
import { Pair } from "./Pair";
import { SignedOut, Unreachable, getState, type PhoneState } from "./api";
import { useKeyboardInset } from "./keyboard";
import { StatusMark, TabBar, type TabId } from "./ui";

const VALID_TABS: readonly TabId[] = ["today", "chat", "approvals", "more"];

export function parseInitialTab(search: string = window.location.search): TabId {
  const param = new URLSearchParams(search).get("tab");
  if (param && (VALID_TABS as readonly string[]).includes(param)) {
    return param as TabId;
  }
  return "today";
}

type ScreenState =
  | { kind: "loading" }
  | { kind: "pair" }
  | { kind: "unreachable" }
  | { kind: "error"; message: string }
  | { kind: "ready"; data: PhoneState };

const TAB_TITLES: Record<TabId, string> = {
  today: "Today",
  chat: "Chat",
  approvals: "Approvals",
  more: "More",
};

export function App() {
  useKeyboardInset();
  const [screen, setScreen] = useState<ScreenState>({ kind: "loading" });
  const [tab, setTab] = useState<TabId>(() => parseInitialTab());
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Tab") {
        document.documentElement.dataset.kbd = "1";
      }
    };
    const onPointerDown = () => {
      delete document.documentElement.dataset.kbd;
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("pointerdown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("pointerdown", onPointerDown);
    };
  }, []);

  const loadState = useCallback(async () => {
    setChecking(true);
    try {
      const data = await getState();
      setScreen({ kind: "ready", data });
    } catch (err) {
      if (err instanceof SignedOut) {
        setScreen({ kind: "pair" });
      } else if (err instanceof Unreachable) {
        setScreen({ kind: "unreachable" });
      } else {
        setScreen({
          kind: "error",
          message: err instanceof Error && err.message ? err.message : "Could not reach Astryn.",
        });
      }
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    void loadState();
  }, [loadState]);

  if (screen.kind === "loading") {
    return (
      <div className="app-shell">
        <main className="state">
          <p className="lead" role="status">
            Connecting…
          </p>
        </main>
      </div>
    );
  }

  if (screen.kind === "pair") {
    return (
      <div className="app-shell">
        <Pair onPaired={() => void loadState()} />
      </div>
    );
  }

  if (screen.kind === "unreachable") {
    return (
      <div className="app-shell">
        <main className="state">
          <StatusMark kind="off" />
          <h2>Your PC is off, asleep or not on Tailscale</h2>
          <p className="lead">
            Astryn lives on your PC, so there is nothing to show until this phone can reach it.
          </p>
          <ul className="panel">
            <li>
              <div className="set-row">
                <span className="body">Is the PC on and awake?</span>
              </div>
            </li>
            <li>
              <div className="set-row">
                <span className="body">Is Tailscale on, on both?</span>
              </div>
            </li>
            <li>
              <div className="set-row">
                <span className="body">Is Astryn running on the PC?</span>
              </div>
            </li>
          </ul>
          <div className="foot">
            <p className="field-help state-status" role="status">
              {checking ? "Checking…" : "Try again once your PC is reachable."}
            </p>
            <button
              type="button"
              className="btn primary block"
              disabled={checking}
              onClick={() => void loadState()}
            >
              Try again
            </button>
          </div>
        </main>
      </div>
    );
  }

  if (screen.kind === "error") {
    return (
      <div className="app-shell">
        <main className="state">
          <StatusMark kind="urgent" />
          <h2>Could not open Astryn</h2>
          <p className="lead" role="alert">
            {screen.message}
          </p>
          <div className="foot">
            <button
              type="button"
              className="btn primary block"
              disabled={checking}
              onClick={() => void loadState()}
            >
              Try again
            </button>
          </div>
        </main>
      </div>
    );
  }

  const title = TAB_TITLES[tab];

  return (
    <div className="app-shell">
      <div className="layer">
        <header className="topbar head">
          <h2>{title}</h2>
          {tab === "today" ? (
            <span className="legend">
              <span className="dot" aria-hidden="true" />
              Connected
            </span>
          ) : null}
        </header>
        <main className="scroll" tabIndex={0} aria-label={title}>
          <div className="face">
            <p className="placeholder-note">Nothing here yet.</p>
          </div>
        </main>
        <TabBar
          active={tab}
          onSelect={setTab}
          pendingApprovals={screen.data.pendingApprovals}
        />
      </div>
    </div>
  );
}
