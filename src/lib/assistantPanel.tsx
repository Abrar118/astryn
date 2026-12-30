import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

export type AssistantPanelContext = {
  open: boolean;
  setOpen: (open: boolean) => void;
  toggle: () => void;
};

const AssistantPanelCtx = createContext<AssistantPanelContext | null>(null);

function captureOpener(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  const active = document.activeElement;
  return active instanceof HTMLElement && active !== document.body ? active : null;
}

function restoreFocus(opener: HTMLElement | null) {
  if (opener && opener.isConnected) {
    opener.focus();
  }
}

export function AssistantPanelProvider({ children }: { children: ReactNode }) {
  const [open, setOpenState] = useState(false);
  const openRef = useRef(false);
  const openerRef = useRef<HTMLElement | null>(null);

  const setOpen = useCallback((next: boolean) => {
    if (next === openRef.current) return;
    if (next) {
      openerRef.current = captureOpener();
      openRef.current = true;
      setOpenState(true);
    } else {
      const opener = openerRef.current;
      openerRef.current = null;
      openRef.current = false;
      setOpenState(false);
      restoreFocus(opener);
    }
  }, []);

  const toggle = useCallback(() => {
    setOpen(!openRef.current);
  }, [setOpen]);

  const value = useMemo<AssistantPanelContext>(
    () => ({ open, setOpen, toggle }),
    [open, setOpen, toggle],
  );

  return (
    <AssistantPanelCtx.Provider value={value}>
      {children}
    </AssistantPanelCtx.Provider>
  );
}

export function useAssistantPanel(): AssistantPanelContext {
  const ctx = useContext(AssistantPanelCtx);
  if (!ctx) throw new Error("useAssistantPanel must be used within AssistantPanelProvider");
  return ctx;
}
