import { useState, type FormEvent } from "react";
import { Failed, Unreachable, pairPhone } from "./api";
import { Icon, StatusMark } from "./ui";

export function isStandalone(win: Window = window): boolean {
  const nav = win.navigator as Navigator & { standalone?: boolean };
  if (nav.standalone === true) {
    return true;
  }
  if (typeof win.matchMedia === "function") {
    return win.matchMedia("(display-mode: standalone)").matches;
  }
  return false;
}

export interface PairProps {
  onPaired: () => void;
}

function pairErrorMessage(err: unknown): string {
  if (err instanceof Unreachable) {
    return "Your PC is off, asleep or not on Tailscale. Check both devices and try again.";
  }
  if (err instanceof Failed && err.status === 403) {
    return "That code didn't match or has expired. Check the code on your PC and try again.";
  }
  if (err instanceof Failed && err.status === 400) {
    return err.message || "Check the code and device name and try again.";
  }
  if (err instanceof Error && err.message) {
    return err.message;
  }
  return "Could not pair this iPhone. Try again.";
}

export function Pair({ onPaired }: PairProps) {
  const [bypassHint, setBypassHint] = useState(() => isStandalone());
  const [code, setCode] = useState("");
  const [name, setName] = useState("iPhone");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (!bypassHint) {
    return (
      <main className="state">
        <h2>Add Astryn to your Home Screen</h2>
        <p className="lead">
          Notifications need the Home Screen app. Add Astryn now, then open it from your Home
          Screen to pair this iPhone.
        </p>
        <ol className="panel" aria-label="How to add Astryn">
          <li className="set-row">
            <span className="step-num" aria-hidden="true">
              1
            </span>
            <span className="body">
              Tap Share
              <span>In Safari&apos;s toolbar</span>
            </span>
            <Icon name="share" className="step-icon" />
          </li>
          <li className="set-row">
            <span className="step-num" aria-hidden="true">
              2
            </span>
            <span className="body">
              Tap Add to Home Screen
              <span>Then open Astryn from there to pair</span>
            </span>
            <Icon name="plus" className="step-icon" />
          </li>
        </ol>
        <div className="foot">
          <button
            type="button"
            className="pair-alt btn block"
            onClick={() => setBypassHint(true)}
          >
            Pair here anyway
          </button>
        </div>
      </main>
    );
  }

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (code.length !== 8 || busy) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await pairPhone(code, name.trim());
      onPaired();
    } catch (err) {
      setError(pairErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="state" onSubmit={handleSubmit} noValidate>
      <h2>Pair this iPhone</h2>
      <p className="lead">
        Open Astryn on your PC and choose to pair a phone. Type the 8-digit code it shows. Both
        devices need Tailscale on.
      </p>
      <div className="code-wrap">
        <label className="form-label" htmlFor="pair-code">
          8-digit code
        </label>
        <input
          id="pair-code"
          className="field code"
          type="text"
          inputMode="numeric"
          autoComplete="one-time-code"
          maxLength={8}
          placeholder="00000000"
          value={code}
          aria-invalid={error !== null}
          aria-describedby={error ? "code-help code-error" : "code-help"}
          onChange={(event) => {
            const digits = event.target.value.replace(/\D/g, "").slice(0, 8);
            setCode(digits);
            if (error) {
              setError(null);
            }
          }}
        />
        {error ? (
          <p className="err" id="code-error" role="alert">
            <StatusMark kind="urgent" />
            <span>{error}</span>
          </p>
        ) : null}
        <p className="field-help" id="code-help">
          {code.length} of 8 digits
        </p>

        <label className="form-label form-gap" htmlFor="pair-name">
          Device name <span>Optional</span>
        </label>
        <input
          id="pair-name"
          className="field"
          type="text"
          maxLength={64}
          autoComplete="off"
          placeholder="For example, My iPhone"
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
      </div>
      <div className="foot">
        <button type="submit" className="btn primary block" disabled={code.length !== 8 || busy}>
          {busy ? "Pairing…" : "Pair this iPhone"}
        </button>
      </div>
    </form>
  );
}
