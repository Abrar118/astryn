import { useCallback, useEffect, useState } from "react";
import { SignedOut, getWork, type Work as WorkData, type WorkRow } from "./api";
import { StatusMark } from "./ui";

const SECTIONS = [
  { key: "review", title: "To review" },
  { key: "mine", title: "My merge requests" },
  { key: "tickets", title: "Tickets" },
  { key: "tasks", title: "Tasks" },
] as const;

function Row({ row }: { row: WorkRow }) {
  const body = (
    <>
      <StatusMark kind={row.late ? "urgent" : "normal"} />
      <span className="body">
        <span className="t">{row.title}</span>
        {row.note ? <span className="d">{row.note}</span> : null}
      </span>
    </>
  );
  // Local tasks have no web page to open.
  return /^https?:\/\//i.test(row.url) ? (
    <a className="row" href={row.url} target="_blank" rel="noreferrer">
      {body}
    </a>
  ) : (
    <div className="row">{body}</div>
  );
}

export function Work({ wide = false, onSignedOut }: { wide?: boolean; onSignedOut: () => void }) {
  const [data, setData] = useState<WorkData | null>(null);
  const [failed, setFailed] = useState(false);

  const load = useCallback(async () => {
    try {
      setData(await getWork());
      setFailed(false);
    } catch (err) {
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      setFailed(true);
    }
  }, [onSignedOut]);

  useEffect(() => {
    void load();
    const onVisible = () => {
      if (document.visibilityState === "visible") void load();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [load]);

  const sections = SECTIONS.filter(({ key }) => data?.[key]?.length);

  const page = (
    <>
      <header className={wide ? "topbar head wide-more-head" : "topbar head"}>
        <h2>Work</h2>
        <button type="button" className="btn ghost" onClick={() => void load()}>
          Refresh
        </button>
      </header>
      <div className="scroll" tabIndex={0} aria-label="Work">
        <div className="face">
          {failed ? (
            <p className="err decision-err" role="alert">
              <StatusMark kind="urgent" />
              <span>Could not load your work.</span>
            </p>
          ) : null}
          {data?.errors?.map((error) => (
            <p key={error} className="placeholder-note">
              {error}
            </p>
          ))}
          {data === null && !failed ? <p className="placeholder-note">Loading…</p> : null}
          {data !== null && sections.length === 0 ? (
            <p className="placeholder-note">Nothing open right now.</p>
          ) : null}
          {sections.map(({ key, title }) => (
            <section key={key} aria-label={title}>
              <div className="group-head">
                <h3>
                  {title}
                  <span className="count">{data![key]!.length}</span>
                </h3>
              </div>
              <ul className="panel">
                {data![key]!.map((row, index) => (
                  <li key={`${row.url}-${index}`}>
                    <Row row={row} />
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      </div>
    </>
  );
  // The middle column of the browser layout needs the same frame as More.
  return wide ? <div className="layer wide-more">{page}</div> : page;
}
