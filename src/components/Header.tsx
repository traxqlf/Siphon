import { ArrowDownToLine, FolderOpen, Plus, Settings } from "lucide-react";
import { basename, formatSpeed } from "../lib/format";
import { cx, Switch } from "./ui";

interface HeaderProps {
  watcherEnabled: boolean;
  onToggleWatcher: (next: boolean) => void;
  downloadDir: string;
  onPickFolder: () => void;
  onAdd: () => void;
  /** Global download speed from aria2c, in bytes per second. */
  downloadSpeed: number;
  onOpenSettings: () => void;
  settingsOpen: boolean;
}

/** The macOS window has an overlay title bar: the traffic lights need room. */
const isMac = navigator.userAgent.includes("Mac OS X");

export function Header({
  watcherEnabled,
  onToggleWatcher,
  downloadDir,
  onPickFolder,
  onAdd,
  downloadSpeed,
  onOpenSettings,
  settingsOpen,
}: HeaderProps) {
  return (
    <header className="relative h-[54px] shrink-0 border-b border-line/70">
      {/* Native window drag area (title bar overlay). */}
      <div data-tauri-drag-region className="absolute inset-0" />

      <div
        className={cx(
          "pointer-events-none relative z-10 flex h-full items-center justify-between gap-4 pr-4",
          isMac ? "pl-[86px]" : "pl-4",
        )}
      >
        <div className="pointer-events-auto flex items-center gap-2.5">
          <div className="grid h-[22px] w-[22px] place-items-center rounded-[7px] bg-gradient-to-b from-[#8f9cff] to-[#5f6ce0] shadow-[0_0_16px_rgba(123,139,255,0.28)]">
            <ArrowDownToLine size={12} strokeWidth={2.6} className="text-[#0b0d12]" />
          </div>
          <span className="text-[13.5px] font-semibold tracking-[-0.01em] text-ink">
            Siphon
          </span>
          {downloadSpeed > 0 ? (
            <span className="tabular ml-1 flex items-center gap-1 rounded-md border border-line bg-white/[0.03] px-1.5 py-[2px] text-[10.5px] text-muted">
              <ArrowDownToLine size={10} strokeWidth={2.2} className="text-accent" />
              {formatSpeed(downloadSpeed)}
            </span>
          ) : null}
        </div>

        <div className="pointer-events-auto flex items-center gap-2">
          <div className="flex h-8 items-center gap-2 rounded-lg border border-line bg-white/[0.02] pl-2.5 pr-2">
            <span className="text-[11.5px] text-muted">Presse-papiers</span>
            <Switch
              checked={watcherEnabled}
              onChange={onToggleWatcher}
              label="Écoute du presse-papiers"
            />
          </div>

          <button
            type="button"
            onClick={onPickFolder}
            title={downloadDir || "Choisir un dossier"}
            className="flex h-8 max-w-[240px] items-center gap-2 rounded-lg border border-line bg-white/[0.02] px-2.5 text-muted transition-colors hover:bg-white/[0.05] hover:text-ink"
          >
            <FolderOpen size={13} strokeWidth={2} className="shrink-0" />
            <span className="truncate text-[11.5px] text-ink/80">
              {basename(downloadDir)}
            </span>
          </button>

          <button
            type="button"
            onClick={onAdd}
            className="flex h-8 items-center gap-1.5 rounded-lg border border-accent/40 bg-accent/15 px-2.5 text-[12px] font-medium text-accent transition-colors hover:bg-accent/25"
          >
            <Plus size={14} strokeWidth={2.4} />
            Ajouter
          </button>

          <button
            type="button"
            onClick={onOpenSettings}
            aria-label="Paramètres"
            title="Paramètres"
            className={cx(
              "grid h-8 w-8 place-items-center rounded-lg border border-line bg-white/[0.02] transition-colors hover:bg-white/[0.05] hover:text-ink",
              settingsOpen ? "border-accent/40 bg-accent/10 text-accent" : "text-muted",
            )}
          >
            <Settings size={14} strokeWidth={2} />
          </button>
        </div>
      </div>
    </header>
  );
}
