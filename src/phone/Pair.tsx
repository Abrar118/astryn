import { useState, type FormEvent } from "react";
import { Failed, Unreachable, pairPhone } from "./api";
import {
  detectBrowser,
  detectDevice,
  deviceLabel,
  isStandalone,
  suggestedDeviceName,
  type BrowserKind,
  type DeviceKind,
} from "./device";
import { Icon, StatusMark } from "./ui";

export { isStandalone };

export interface PairProps {
  onPaired: () => void;
}

function pairErrorMessage(err: unknown, thisDevice: string): string {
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
  return `Could not pair ${thisDevice}. Try again.`;
}

function installHintText(device: DeviceKind, browser: BrowserKind): string | null {
  if (device === "mac" && browser === "safari") {
    return "Optional: to keep Astryn in your Dock, choose File, then Add to Dock.";
  }
  if (browser === "chromium") {
    return "Optional: to install Astryn, click “Install Astryn” in the address bar.";
  }
  return null;
}

export function Pair({ onPaired }: PairProps) {
  const device = detectDevice();
  const isIphone = device === "iphone";
  const browser = detectBrowser();
  const standalone = isStandalone();
  const thisDevice = deviceLabel(device);
  const suggestedName = suggestedDeviceName(device);
  const installHint = !isIphone && !standalone ? installHintText(device, browser) : null;

  const [bypassHint, setBypassHint] = useState(() => !isIphone || standalone);
  const [code, setCode] = useState("");
  const [name, setName] = useState(() => suggestedName);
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
      setError(pairErrorMessage(err, thisDevice));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="state" onSubmit={handleSubmit} noValidate>
      <h2>Pair {thisDevice}</h2>
      <p className="lead">
        {isIphone
          ? "Open Astryn on your PC and choose to pair a phone. Type the 8-digit code it shows. Both devices need Tailscale on."
          : "Open Astryn on your PC and choose to pair a phone or computer. Type the 8-digit code it shows. Both devices need Tailscale on."}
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
          placeholder={`For example, My ${suggestedName}`}
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
        {installHint ? <p className="form-help">{installHint}</p> : null}
      </div>
      <div className="foot">
        <button type="submit" className="btn primary block" disabled={code.length !== 8 || busy}>
          {busy ? "Pairing…" : `Pair ${thisDevice}`}
        </button>
      </div>
    </form>
  );
}
