import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { GooeyToaster, gooeyToast } from "goey-toast";
import "goey-toast/styles.css";
import { AppShell } from "@/components/AppShell";
import { useScheme } from "@/lib/theme";

function App() {
  const scheme = useScheme();
  useEffect(() => {
    void invoke<string | null>("take_crash_note")
      .then((file) => {
        if (file) {
          gooeyToast.warning("Astryn closed unexpectedly last time", {
            description: `Crash file: ${file}`,
            duration: 20_000,
          });
        }
      })
      .catch(() => {});
  }, []);
  return (
    <>
      <AppShell />
      <GooeyToaster position="top-center" theme={scheme} showProgress closeButton="top-left" />
    </>
  );
}

export default App;
