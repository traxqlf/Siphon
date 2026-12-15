import {
  ArrowDownToLine,
  CircleAlert,
  CircleCheck,
  Clock,
  LoaderCircle,
  Pause,
  Play,
  RotateCcw,
  Trash2,
  Download,
} from "lucide-react";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  percentOf,
  relativeTime,
} from "../lib/format";
import type { DownloadItem, DownloadsSnapshot } from "../lib/types";
import { Badge, EmptyState, IconButton, cx } from "./ui";

interface DownloadsProps {
  snapshot: DownloadsSnapshot | null;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onRemove: (id: string) => void;
  onRetry: (id: string) => void;
}

const STATUS_LABEL: Record<DownloadItem["status"], string> = {
  active: "En cours",
  waiting: "En attente",
  paused: "En pause",
  complete: "Terminé",
  error: "Erreur",
  removed: "Supprimé",
};

function statusIcon(status: DownloadItem["status"]) {
  switch (status) {
    case "active":
      return <LoaderCircle size={15} className="animate-spin text-accent" />;
    case "paused":
      return <Pause size={14} className="text-muted" />;
    case "waiting":
      return <Clock size={14} className="text-muted" />;
    case "complete":
      return <CircleCheck size={15} className="text-ok" />;
    case "error":
      return <CircleAlert size={15} className="text-danger" />;
    default:
      return <ArrowDownToLine size={15} className="text-muted" />;
  }
}

function barColor(status: DownloadItem["status"]): string {
  switch (status) {
    case "complete":
      return "bg-ok";
    case "error":
      return "bg-danger";
    case "paused":
    case "waiting":
      return "bg-[#5b6172]";
    default:
      return "bg-gradient-to-r from-[#6473ff] to-[#8f9cff]";
  }
}

function Row({
  item,
  onPause,
  onResume,
  onRemove,
  onRetry,
}: {
  item: DownloadItem;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onRemove: (id: string) => void;
  onRetry: (id: string) => void;
}) {
  const finished = item.status === "complete";
  const percent = finished ? 100 : percentOf(item.completedLength, item.totalLength);
  const canPause = item.status === "active" || item.status === "waiting";
  const canResume = item.status === "paused";
  const nowSeconds = Math.floor(Date.now() / 1000);
  const finishedAt = item.finishedAt ?? item.addedAt;

  return (
    <li className="group px-4 py-3">
      <div className="flex items-start gap-3">
        <div className="mt-[2px] grid h-[18px] w-[18px] shrink-0 place-items-center">
          {item.extracting ? (
            <LoaderCircle size={15} className="animate-spin text-accent" />
          ) : item.waitingForParts ? (
            <Clock size={14} className="text-warn" />
          ) : (
            statusIcon(item.status)
          )}
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex items-baseline justify-between gap-3">
            <p className="truncate text-[13px] leading-tight text-ink">{item.filename}</p>
            <span className="tabular shrink-0 text-[11px] text-muted">
              {finished ? "100 %" : `${Math.floor(percent)} %`}
            </span>
          </div>

          <div className="mt-2 h-[3px] overflow-hidden rounded-full bg-white/[0.06]">
            <div
              className={cx(
                "h-full rounded-full transition-[width] duration-700 ease-out",
                barColor(item.status),
              )}
              style={{ width: `${Math.max(percent, item.status === "active" ? 1 : 0)}%` }}
            />
          </div>

          <div className="mt-2 flex items-center justify-between gap-3 text-[11px] text-muted">
            <span className="tabular truncate">
              {formatBytes(item.completedLength)}
              {item.totalLength > 0 ? ` / ${formatBytes(item.totalLength)}` : ""}
              {item.status === "active" && item.speed > 0 ? (
                <span className="text-ink/60"> · {formatSpeed(item.speed)}</span>
              ) : null}
            </span>

            <span className="tabular flex shrink-0 items-center gap-1.5">
              {item.status === "error" ? (
                <Badge tone="danger">Échec</Badge>
              ) : (
                <>
                  <span className="text-muted/80">{STATUS_LABEL[item.status]}</span>
                  {item.extracting ? (
                    <span className="text-accent/90">· dézippage en cours</span>
                  ) : item.waitingForParts ? (
                    <span className="text-warn/90">· dézippage en attente des autres parties</span>
                  ) : (
                    <>
                      {item.status === "active" && item.etaSeconds !== null ? (
                        <span className="text-muted/60">· {formatEta(item.etaSeconds)}</span>
                      ) : null}
                      {finished ? (
                        <span className="text-muted/60">
                          · {relativeTime(Math.max(0, nowSeconds - finishedAt))}
                        </span>
                      ) : null}
                    </>
                  )}
                </>
              )}
            </span>
          </div>

          {item.error ? (
            <p className="mt-1.5 truncate text-[11px] text-danger/90">{item.error}</p>
          ) : null}
          {item.extractError ? (
            <p className="mt-1.5 truncate text-[11px] text-warn/90">{item.extractError}</p>
          ) : null}
        </div>

        <div className="flex shrink-0 items-center gap-0.5 opacity-60 transition-opacity group-hover:opacity-100">
          {canPause ? (
            <IconButton label="Mettre en pause" onClick={() => onPause(item.id)}>
              <Pause size={14} />
            </IconButton>
          ) : null}
          {canResume ? (
            <IconButton label="Reprendre" onClick={() => onResume(item.id)}>
              <Play size={14} />
            </IconButton>
          ) : null}
          {item.status === "error" ? (
            <button
              type="button"
              onClick={() => onRetry(item.id)}
              className="ml-1 flex items-center gap-1.5 rounded-lg border border-line px-2 py-1 text-[11px] text-ink/80 transition-colors hover:border-accent/40 hover:bg-white/[0.04] hover:text-ink"
            >
              <RotateCcw size={11} strokeWidth={2.2} />
              Réessayer
            </button>
          ) : null}
          <IconButton
            label="Supprimer"
            onClick={() => onRemove(item.id)}
            className="hover:bg-danger/10 hover:text-danger"
          >
            <Trash2 size={14} />
          </IconButton>
        </div>
      </div>
    </li>
  );
}

export function Downloads({
  snapshot,
  onPause,
  onResume,
  onRemove,
  onRetry,
}: DownloadsProps) {
  const items = snapshot?.items ?? [];
  const completeCount = items.filter((item) => item.status === "complete").length;
  const errorCount = items.filter((item) => item.status === "error").length;
  // Sum of the visible rows: the engine's global speed can stay stale right
  // after a pause, which showed a non-zero speed next to a paused transfer.
  const liveSpeed = items.reduce(
    (sum, item) => (item.status === "active" ? sum + item.speed : sum),
    0,
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="min-h-0 flex-1 overflow-y-auto rounded-2xl border border-line bg-surface/60 backdrop-blur-xl">
        {items.length === 0 ? (
          <EmptyState
            icon={<Download size={18} strokeWidth={1.8} />}
            title="Aucun téléchargement"
            hint="Les transferts lancés depuis le collecteur apparaissent ici, avec leur progression, leur vitesse et leur temps restant."
          />
        ) : (
          <ul className="divide-y divide-line/60">
            {items.map((item) => (
              <Row
                key={item.id}
                item={item}
                onPause={onPause}
                onResume={onResume}
                onRemove={onRemove}
                onRetry={onRetry}
              />
            ))}
          </ul>
        )}
      </div>

      <div className="flex items-center justify-between gap-4 rounded-2xl border border-line bg-surface/60 px-4 py-2.5 text-[11.5px] text-muted backdrop-blur-xl">
        <span className="tabular">
          {snapshot?.active ?? 0} actif{(snapshot?.active ?? 0) > 1 ? "s" : ""}
          <span className="px-1.5 text-line">·</span>
          {snapshot?.waiting ?? 0} en attente
          <span className="px-1.5 text-line">·</span>
          {completeCount} terminé{completeCount > 1 ? "s" : ""}
          {errorCount > 0 ? (
            <>
              <span className="px-1.5 text-line">·</span>
              <span className="text-danger/80">
                {errorCount} en échec
              </span>
            </>
          ) : null}
        </span>
        <span className="tabular flex items-center gap-1.5 text-ink/70">
          <ArrowDownToLine size={12} strokeWidth={2} />
          {formatSpeed(liveSpeed)}
        </span>
      </div>
    </div>
  );
}
