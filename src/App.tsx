import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { CircleAlert, X } from "lucide-react";
import { AddUrlDialog } from "./components/AddUrlDialog";
import { Collector } from "./components/Collector";
import { Downloads } from "./components/Downloads";
import { Header } from "./components/Header";
import { SettingsPage } from "./components/SettingsPage";
import { Tabs, type TabKey } from "./components/Tabs";
import { api } from "./lib/api";
import { filenameFromUrl, hostFromUrl } from "./lib/format";
import type {
  CapturedLink,
  CollectorItem,
  DaemonStatus,
  DownloadsSnapshot,
} from "./lib/types";

type Notice = { text: string; kind: "error" | "info" };

export default function App() {
  const [tab, setTab] = useState<TabKey>("collector");
  const [collector, setCollector] = useState<CollectorItem[]>([]);
  const [snapshot, setSnapshot] = useState<DownloadsSnapshot | null>(null);
  const [daemon, setDaemon] = useState<DaemonStatus | null>(null);
  const [watcher, setWatcher] = useState(false);
  const [downloadDir, setDownloadDir] = useState("");
  const [addOpen, setAddOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [globalSpeed, setGlobalSpeed] = useState(0);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const initialTabChosen = useRef(false);
  // Cleared when the view goes away: a poll that answers late must not touch the
  // state of an unmounted tree.
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    [],
  );

  const refresh = useCallback(async () => {
    try {
      const next = await api.downloadsStatus();
      if (alive.current) setSnapshot(next);
      return next;
    } catch (error) {
      if (alive.current) setNotice({ text: String(error), kind: "error" });
      return null;
    }
  }, []);

  const refreshDaemon = useCallback(async () => {
    try {
      const status = await api.daemonStatus();
      if (alive.current) setDaemon(status);
    } catch (error) {
      if (alive.current) setNotice({ text: String(error), kind: "error" });
    }
  }, []);

  // The banner button restarts the engine for real: reading the status again
  // would only show the same dead state. A manual restart fills the watchdog's
  // budget again, so the banner goes away with it.
  const retryEngine = useCallback(async () => {
    setRetrying(true);
    try {
      await api.restartEngine();
    } catch (error) {
      if (alive.current) setNotice({ text: String(error), kind: "error" });
    }
    await refreshDaemon();
    if (alive.current) setRetrying(false);
  }, [refreshDaemon]);

  // Bootstrap: daemon status + persisted settings.
  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const [status, settings] = await Promise.all([
          api.daemonStatus(),
          api.getSettings(),
        ]);
        if (!active) return;
        setDaemon(status);
        setWatcher(settings.clipboardWatcher);
        setDownloadDir(settings.downloadDir);
      } catch (error) {
        if (active) setNotice({ text: String(error), kind: "error" });
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  // Poll the queue (one lightweight multicall per tick) and the engine state,
  // so the banner follows a crash and the relaunch of the watchdog.
  useEffect(() => {
    let active = true;

    const boot = async () => {
      const first = await refresh();
      if (!active || initialTabChosen.current) return;
      initialTabChosen.current = true;
      // Restored queue or history: show it instead of the empty collector.
      if (first && first.items.length > 0) setTab("downloads");
    };
    void boot();

    // One poll at a time: a hung engine must not stack up requests, whose
    // answers could then arrive out of order.
    let busy = false;
    const id = window.setInterval(async () => {
      if (!active || busy) return;
      busy = true;
      await Promise.all([refresh(), refreshDaemon()]);
      busy = false;
    }, 900);

    return () => {
      active = false;
      window.clearInterval(id);
    };
  }, [refresh, refreshDaemon]);

  // Global engine speed for the header (aria2.getGlobalStat).
  useEffect(() => {
    let active = true;
    const tick = async () => {
      try {
        const stats = await api.globalStats();
        if (active) setGlobalSpeed(stats.downloadSpeed);
      } catch {
        if (active) setGlobalSpeed(0);
      }
    };
    void tick();
    const id = window.setInterval(tick, 1000);
    return () => {
      active = false;
      window.clearInterval(id);
    };
  }, []);

  // Auto-dismiss notices.
  useEffect(() => {
    if (!notice) return;
    const id = window.setTimeout(() => setNotice(null), 7000);
    return () => window.clearTimeout(id);
  }, [notice]);

  // A link already in the collector is not added twice: its id is the link, so
  // two copies would be one row. The engine decides for everything else, and
  // says why it refuses.
  const addCaptured = useCallback((links: CapturedLink[]) => {
    setCollector((previous) => {
      const known = new Set(previous.map((item) => item.url));
      const next = [...previous];
      for (const link of links) {
        if (known.has(link.url)) continue;
        known.add(link.url);
        next.push({ ...link, id: link.url, selected: true });
      }
      return next.length === previous.length ? previous : next;
    });
  }, []);

  // Clipboard events from the Rust watcher.
  useEffect(() => {
    const pending = listen<CapturedLink[]>("links-captured", (event) => {
      addCaptured(event.payload);
    });
    return () => {
      pending.then((unlisten) => unlisten()).catch(() => undefined);
    };
  }, [addCaptured]);

  const handleToggleWatcher = useCallback(async (enabled: boolean) => {
    try {
      const settings = await api.setClipboardWatcher(enabled);
      setWatcher(settings.clipboardWatcher);
    } catch (error) {
      setNotice({ text: String(error), kind: "error" });
    }
  }, []);

  const handlePickFolder = useCallback(async () => {
    try {
      const picked = await open({
        directory: true,
        multiple: false,
        title: "Dossier de destination",
        defaultPath: downloadDir || undefined,
      });
      if (typeof picked === "string") {
        const settings = await api.setDownloadDir(picked);
        setDownloadDir(settings.downloadDir);
      }
    } catch (error) {
      setNotice({ text: String(error), kind: "error" });
    }
  }, [downloadDir]);

  const handleManualAdd = useCallback(
    (urls: string[]) => {
      addCaptured(
        urls.map((url) => ({
          url,
          filename: filenameFromUrl(url),
          host: hostFromUrl(url),
        })),
      );
      setTab("collector");
    },
    [addCaptured],
  );

  const handleToggleItem = useCallback((id: string) => {
    setCollector((previous) =>
      previous.map((item) =>
        item.id === id ? { ...item, selected: !item.selected } : item,
      ),
    );
  }, []);

  const handleRemoveItem = useCallback((id: string) => {
    setCollector((previous) => previous.filter((item) => item.id !== id));
  }, []);

  const handleStart = useCallback(async () => {
    const urls = collector.filter((item) => item.selected).map((item) => item.url);
    if (urls.length === 0) return;

    setBusy(true);
    try {
      const outcomes = await api.addUrls(urls, downloadDir || null);
      const started = new Set(
        outcomes.filter((outcome) => outcome.gid).map((outcome) => outcome.url),
      );
      const failures = outcomes.filter((outcome) => !outcome.gid);

      if (started.size > 0) {
        setCollector((previous) =>
          previous.filter((item) => !started.has(item.url)),
        );
        setTab("downloads");
        await refresh();
      }
      if (failures.length > 0) {
        setNotice({
          text: `${failures.length} lien(s) refusé(s) : ${failures[0].error ?? "erreur inconnue"}`,
          kind: "error",
        });
      }
    } catch (error) {
      setNotice({ text: String(error), kind: "error" });
    } finally {
      setBusy(false);
    }
  }, [collector, downloadDir, refresh]);

  const handlePause = useCallback(
    async (id: string) => {
      try {
        await api.pause(id);
        await refresh();
      } catch (error) {
        setNotice({ text: String(error), kind: "error" });
      }
    },
    [refresh],
  );

  const handleResume = useCallback(
    async (id: string) => {
      try {
        await api.resume(id);
        await refresh();
      } catch (error) {
        setNotice({ text: String(error), kind: "error" });
      }
    },
    [refresh],
  );

  const handleRetry = useCallback(
    async (id: string) => {
      try {
        await api.retry(id);
        await refresh();
      } catch (error) {
        setNotice({ text: String(error), kind: "error" });
      }
    },
    [refresh],
  );

  const handleRemoveDownload = useCallback(
    async (id: string) => {
      try {
        await api.remove(id);
        setSnapshot((previous) =>
          previous
            ? { ...previous, items: previous.items.filter((item) => item.id !== id) }
            : previous,
        );
      } catch (error) {
        setNotice({ text: String(error), kind: "error" });
      }
    },
    [],
  );

  const items = snapshot?.items ?? [];

  return (
    <div className="app-bg flex h-full flex-col text-ink">
      <Header
        watcherEnabled={watcher}
        onToggleWatcher={(next) => void handleToggleWatcher(next)}
        downloadDir={downloadDir}
        onPickFolder={() => void handlePickFolder()}
        onAdd={() => setAddOpen(true)}
        downloadSpeed={globalSpeed}
        onOpenSettings={() => setSettingsOpen(true)}
        settingsOpen={settingsOpen}
      />

      <Tabs
        active={tab}
        onChange={setTab}
        collectorCount={collector.length}
        downloadsCount={items.length}
      />

      <main className="flex min-h-0 flex-1 flex-col gap-2.5 px-5 pb-5">
        {daemon && !daemon.running ? (
          <div className="siphon-fade flex items-start gap-2.5 rounded-xl border border-danger/25 bg-danger/[0.07] px-3 py-2.5">
            <CircleAlert size={14} className="mt-[1px] shrink-0 text-danger" />
            <div className="min-w-0 flex-1">
              <p className="text-[11.5px] leading-relaxed text-ink/90">
                {daemon.error ?? "Le moteur aria2c n'est pas disponible."}
              </p>
              {daemon.restartsExhausted ? (
                <p className="mt-0.5 text-[10.5px] font-medium text-danger/90">
                  Siphon a épuisé ses relances automatiques et ne relance plus le
                  moteur. Utilisez « Réessayer » pour le démarrer à nouveau.
                </p>
              ) : null}
              {/* Le message du processus cite déjà le journal : ne pas le répéter. */}
              {daemon.error?.includes(daemon.logPath) ? null : (
                <p className="mt-0.5 truncate text-[10.5px] text-muted">
                  Journal : {daemon.logPath}
                </p>
              )}
            </div>
            <button
              type="button"
              disabled={retrying}
              onClick={() => void retryEngine()}
              className="shrink-0 rounded-md border border-line px-2 py-1 text-[10.5px] text-muted transition-colors hover:text-ink disabled:opacity-50"
            >
              {retrying ? "Redémarrage…" : "Réessayer"}
            </button>
          </div>
        ) : null}

        {notice ? (
          <div className="siphon-fade flex items-center gap-2.5 rounded-xl border border-warn/25 bg-warn/[0.07] px-3 py-2">
            <CircleAlert size={13} className="shrink-0 text-warn" />
            <p className="min-w-0 flex-1 truncate text-[11.5px] text-ink/90">{notice.text}</p>
            <button
              type="button"
              onClick={() => setNotice(null)}
              aria-label="Fermer"
              className="shrink-0 text-muted transition-colors hover:text-ink"
            >
              <X size={13} />
            </button>
          </div>
        ) : null}

        {tab === "collector" ? (
          <Collector
            items={collector}
            downloadDir={downloadDir}
            busy={busy}
            onToggle={handleToggleItem}
            onRemove={handleRemoveItem}
            onStart={() => void handleStart()}
          />
        ) : (
          <Downloads
            snapshot={snapshot}
            onPause={(id) => void handlePause(id)}
            onResume={(id) => void handleResume(id)}
            onRemove={(id) => void handleRemoveDownload(id)}
            onRetry={(id) => void handleRetry(id)}
          />
        )}
      </main>

      {settingsOpen ? (
        <SettingsPage onBack={() => setSettingsOpen(false)} />
      ) : null}

      <AddUrlDialog
        open={addOpen}
        onClose={() => setAddOpen(false)}
        onSubmit={handleManualAdd}
      />
    </div>
  );
}
