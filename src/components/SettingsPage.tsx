import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { Activity, ArrowLeft, Check, Power, RotateCcw } from "lucide-react";
import { api } from "../lib/api";
import type { DownloadEngineConfig } from "../lib/types";
import { Badge, cx, Switch } from "./ui";

const SEGMENT_SIZES = ["1M", "2M", "4M", "8M", "16M"];
const CACHE_SIZES = ["16M", "32M", "64M", "128M", "256M"];

/** Keeps a hand-edited value selectable even when it is not in the list. */
function withCurrent(list: string[], current: string): string[] {
  return list.includes(current) ? list : [...list, current];
}

/** aria2 size spec ("0" or "128M") to whole Mo/s for the inputs. */
function specToMb(spec: string): number {
  const match = /^(\d+)\s*([kmg]?)b?$/i.exec(spec.trim());
  if (!match) return 0;
  const value = Number(match[1]);
  const unit = match[2].toUpperCase();
  if (unit === "K") return Math.round(value / 1024);
  if (unit === "G") return value * 1024;
  return value;
}

function mbToSpec(mb: number): string {
  return mb > 0 ? `${Math.round(mb)}M` : "0";
}

function show(value: string | number | boolean): string {
  return typeof value === "boolean" ? (value ? "oui" : "non") : String(value);
}

function Row({
  title,
  hint,
  value,
  engine,
  children,
}: {
  title: string;
  hint?: string;
  /** Value held by the form. */
  value: string | number | boolean;
  /** Value aria2c reports as active; hidden when it is unknown. */
  engine?: string | number | boolean;
  children: ReactNode;
}) {
  const live = engine === undefined ? null : show(engine);
  const same = live === null || show(value) === live;

  return (
    <div className="flex items-center justify-between gap-4 px-3.5 py-2.5">
      <div className="min-w-0">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[12px] text-ink/90">
          {title}
          {live === null ? null : (
            <span
              title="Valeur réellement active dans aria2c"
              className={cx(
                "tabular rounded px-1 py-[1px] text-[10px] font-normal",
                same ? "bg-ok/10 text-ok/90" : "bg-warn/10 text-warn",
              )}
            >
              actif {live}
            </span>
          )}
        </p>
        {hint ? (
          <p className="mt-0.5 text-[10.5px] leading-4 text-muted">{hint}</p>
        ) : null}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="overflow-hidden rounded-xl border border-line bg-surface/40">
      <h3 className="border-b border-line/70 px-3.5 py-2 text-[10.5px] font-medium uppercase tracking-[0.08em] text-muted">
        {title}
      </h3>
      <div className="divide-y divide-line/50">{children}</div>
    </section>
  );
}

function NumberField({
  value,
  min,
  max,
  suffix,
  onChange,
}: {
  value: number;
  min: number;
  max: number;
  suffix?: string;
  onChange: (next: number) => void;
}) {
  return (
    <div className="flex h-8 items-center gap-1.5 rounded-lg border border-line bg-white/[0.02] px-2 focus-within:border-accent/40">
      <input
        type="number"
        value={value}
        min={min}
        max={max}
        onChange={(event) => {
          const next = Number(event.target.value);
          if (!Number.isFinite(next)) return;
          onChange(Math.min(max, Math.max(min, Math.round(next))));
        }}
        className="tabular w-[48px] bg-transparent text-right text-[12px] text-ink outline-none [appearance:textfield]"
      />
      {suffix ? <span className="text-[10.5px] text-muted">{suffix}</span> : null}
    </div>
  );
}

function SelectField({
  value,
  options,
  onChange,
}: {
  value: string;
  options: string[];
  onChange: (next: string) => void;
}) {
  return (
    <select
      value={value}
      onChange={(event) => onChange(event.target.value)}
      className="h-8 rounded-lg border border-line bg-white/[0.02] px-2 text-[12px] text-ink outline-none focus:border-accent/40"
    >
      {options.map((option) => (
        <option key={option} value={option} className="bg-surface text-ink">
          {option}
        </option>
      ))}
    </select>
  );
}

export function SettingsPage({ onBack }: { onBack: () => void }) {
  const [config, setConfig] = useState<DownloadEngineConfig | null>(null);
  const [extract, setExtract] = useState<{ auto: boolean; keep: boolean } | null>(null);
  const [active, setActive] = useState<DownloadEngineConfig | null>(null);
  const [saving, setSaving] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [status, setStatus] = useState<{ text: string; kind: "ok" | "error" } | null>(
    null,
  );

  /** Re-reads the live values from the engine. */
  const readActive = useCallback(async () => {
    try {
      setActive(await api.activeEngineConfig());
    } catch {
      setActive(null);
    }
  }, []);

  useEffect(() => {
    let alive = true;
    api
      .getSettings()
      .then((settings) => {
        if (!alive) return;
        setConfig(settings.engine);
        setExtract({ auto: settings.autoExtract, keep: settings.keepArchive });
      })
      .catch((error) => {
        if (alive) setStatus({ text: String(error), kind: "error" });
      });
    void readActive();
    return () => {
      alive = false;
    };
  }, [readActive]);

  // The archive settings save on every flip: no "Enregistrer" to forget. The
  // switch follows the saved value, so a failed save leaves it where it was.
  const saveExtract = async (next: { auto: boolean; keep: boolean }) => {
    setStatus(null);
    try {
      const settings = await api.setExtractOptions(next.auto, next.keep);
      setExtract({ auto: settings.autoExtract, keep: settings.keepArchive });
      setStatus({ text: "Réglages des archives enregistrés.", kind: "ok" });
    } catch (error) {
      setStatus({ text: String(error), kind: "error" });
    }
  };

  const update = useCallback(
    <K extends keyof DownloadEngineConfig>(
      key: K,
      value: DownloadEngineConfig[K],
    ) => {
      setStatus(null);
      setConfig((previous) => (previous ? { ...previous, [key]: value } : previous));
    },
    [],
  );

  // Save and reset share the same flow: run, show the new profile, report.
  const run = async (action: () => Promise<DownloadEngineConfig>, done: string) => {
    setSaving(true);
    try {
      setConfig(await action());
      setStatus({ text: done, kind: "ok" });
      await readActive();
    } catch (error) {
      setStatus({ text: String(error), kind: "error" });
    } finally {
      setSaving(false);
    }
  };

  const save = () => {
    if (config) {
      void run(
        () => api.updateEngineConfig(config),
        "Profil enregistré et appliqué au moteur.",
      );
    }
  };

  const reset = () =>
    run(api.resetEngineConfig, "Profil rapide par défaut restauré.");

  const restart = async () => {
    setRestarting(true);
    setStatus(null);
    try {
      await api.restartEngine();
      await readActive();
      setStatus({
        text: "Moteur redémarré : les réglages en attente sont appliqués, la file reprend.",
        kind: "ok",
      });
    } catch (error) {
      setStatus({ text: String(error), kind: "error" });
    } finally {
      setRestarting(false);
    }
  };

  const autoExtract = extract?.auto ?? false;
  const keepArchive = extract?.keep ?? true;

  return (
    <div className="app-bg fixed inset-x-0 bottom-0 top-[54px] z-40 flex min-h-0 flex-col px-5 pt-4">
      <div className="flex items-center justify-between gap-4 pb-3">
        <div className="flex items-center gap-2.5">
          <button
            type="button"
            onClick={onBack}
            className="flex h-8 items-center gap-1.5 rounded-lg border border-line bg-white/[0.02] px-2.5 text-[11.5px] text-muted transition-colors hover:bg-white/[0.05] hover:text-ink"
          >
            <ArrowLeft size={13} strokeWidth={2.2} />
            Retour
          </button>
          <h2 className="text-[13px] font-medium text-ink">Profil du moteur</h2>
          <Badge tone="accent">aria2c</Badge>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => void restart()}
            disabled={restarting || saving || !config}
            title="Applique les réglages en attente (cache disque). Les transferts en cours reprennent."
            className="flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[11.5px] text-muted transition-colors hover:bg-white/[0.04] hover:text-ink disabled:opacity-30"
          >
            <Power size={12} strokeWidth={2.2} />
            {restarting ? "Redémarrage…" : "Redémarrer le moteur"}
          </button>
          <button
            type="button"
            onClick={reset}
            disabled={saving || !config}
            className="flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[11.5px] text-muted transition-colors hover:bg-white/[0.04] hover:text-ink disabled:opacity-30"
          >
            <RotateCcw size={12} strokeWidth={2.2} />
            Valeurs par défaut
          </button>
          <button
            type="button"
            onClick={save}
            disabled={saving || !config}
            className="flex h-8 items-center gap-1.5 rounded-lg border border-accent/40 bg-accent/15 px-2.5 text-[12px] font-medium text-accent transition-colors hover:bg-accent/25 disabled:opacity-30"
          >
            <Check size={13} strokeWidth={2.4} />
            Enregistrer
          </button>
        </div>
      </div>

      {status ? (
        <p
          className={cx(
            "siphon-fade mb-2.5 rounded-lg border px-3 py-1.5 text-[11px]",
            status.kind === "ok"
              ? "border-ok/25 bg-ok/[0.07] text-ok"
              : "border-danger/25 bg-danger/[0.07] text-danger",
          )}
        >
          {status.text}
        </p>
      ) : null}

      <div className="mb-2.5 flex items-center gap-2 rounded-lg border border-line/70 bg-white/[0.015] px-3 py-1.5 text-[10.5px] text-muted">
        <Activity
          size={11}
          strokeWidth={2.2}
          className={cx("shrink-0", active ? "text-accent" : "text-warn")}
        />
        <span className="min-w-0 flex-1">
          {active
            ? "« actif » = valeur réellement utilisée par aria2c. En vert elle est à jour, en orange elle attend."
            : "Valeurs du moteur indisponibles : aria2c ne répond pas."}
        </span>
        <button
          type="button"
          onClick={() => void readActive()}
          className="shrink-0 rounded-md border border-line px-2 py-[3px] text-[10.5px] text-muted transition-colors hover:bg-white/[0.04] hover:text-ink"
        >
          Relire
        </button>
      </div>

      {!config ? (
        <p className="px-1 text-[11.5px] text-muted">Chargement du profil…</p>
      ) : (
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
          <Section title="Archives · enregistré aussitôt">
            <Row
              title="Dézipper après téléchargement"
              hint="Une archive .zip, .tar.gz, .7z ou .rar est extraite dans le dossier du transfert dès qu'elle est complète. Un RAR en plusieurs volumes attend toutes ses parties."
              value={autoExtract}
            >
              <Switch
                checked={autoExtract}
                onChange={(next) => void saveExtract({ auto: next, keep: keepArchive })}
                label="Dézipper après téléchargement"
              />
            </Row>
            <Row
              title="Garder l'archive"
              hint="Sinon elle est supprimée après une extraction réussie."
              value={keepArchive}
            >
              <Switch
                checked={keepArchive}
                onChange={(next) => void saveExtract({ auto: autoExtract, keep: next })}
                label="Garder l'archive"
              />
            </Row>
          </Section>

          <Section title="Connexions">
            <Row
              title="Connexions par serveur"
              hint="Plafonne à 16 : limite imposée par aria2c."
              value={config.maxConnectionPerServer}
              engine={active?.maxConnectionPerServer}
            >
              <NumberField
                value={config.maxConnectionPerServer}
                min={1}
                max={16}
                onChange={(next) => update("maxConnectionPerServer", next)}
              />
            </Row>
            <Row
              title="Segments par fichier"
              hint="Un segment par connexion, au mieux."
              value={config.split}
              engine={active?.split}
            >
              <NumberField
                value={config.split}
                min={1}
                max={16}
                onChange={(next) => update("split", next)}
              />
            </Row>
            <Row
              title="Taille minimale d'un segment"
              hint="aria2c ne coupe jamais en dessous du double de cette taille."
              value={config.minSplitSize}
              engine={active?.minSplitSize}
            >
              <SelectField
                value={config.minSplitSize}
                options={withCurrent(SEGMENT_SIZES, config.minSplitSize)}
                onChange={(next) => update("minSplitSize", next)}
              />
            </Row>
            <Row
              title="Téléchargements simultanés"
              value={config.maxConcurrentDownloads}
              engine={active?.maxConcurrentDownloads}
            >
              <NumberField
                value={config.maxConcurrentDownloads}
                min={1}
                max={16}
                onChange={(next) => update("maxConcurrentDownloads", next)}
              />
            </Row>
          </Section>

          <Section title="Débit et disque">
            <Row
              title="Limite globale"
              hint="0 = aucune limite. Valeur en Mo/s."
              value={config.maxOverallDownloadLimit}
              engine={active?.maxOverallDownloadLimit}
            >
              <NumberField
                value={specToMb(config.maxOverallDownloadLimit)}
                min={0}
                max={10240}
                suffix="Mo/s"
                onChange={(next) => update("maxOverallDownloadLimit", mbToSpec(next))}
              />
            </Row>
            <Row
              title="Limite par fichier"
              hint="0 = aucune limite. Valeur en Mo/s."
              value={config.maxDownloadLimit}
              engine={active?.maxDownloadLimit}
            >
              <NumberField
                value={specToMb(config.maxDownloadLimit)}
                min={0}
                max={10240}
                suffix="Mo/s"
                onChange={(next) => update("maxDownloadLimit", mbToSpec(next))}
              />
            </Row>
            <Row
              title="Cache disque"
              hint="Tampon mémoire avant les écritures. Seule valeur appliquée au prochain lancement."
              value={config.diskCache}
              engine={active?.diskCache}
            >
              <SelectField
                value={config.diskCache}
                options={withCurrent(CACHE_SIZES, config.diskCache)}
                onChange={(next) => update("diskCache", next)}
              />
            </Row>
          </Section>

          <Section title="Délais et reconnexion">
            <Row
              title="Délai de connexion"
              value={config.connectTimeout}
              engine={active?.connectTimeout}
            >
              <NumberField
                value={config.connectTimeout}
                min={1}
                max={600}
                suffix="s"
                onChange={(next) => update("connectTimeout", next)}
              />
            </Row>
            <Row
              title="Délai d'inactivité"
              value={config.timeout}
              engine={active?.timeout}
            >
              <NumberField
                value={config.timeout}
                min={1}
                max={600}
                suffix="s"
                onChange={(next) => update("timeout", next)}
              />
            </Row>
            <Row title="Tentatives" value={config.maxTries} engine={active?.maxTries}>
              <NumberField
                value={config.maxTries}
                min={1}
                max={100}
                onChange={(next) => update("maxTries", next)}
              />
            </Row>
            <Row
              title="Attente entre deux tentatives"
              value={config.retryWait}
              engine={active?.retryWait}
            >
              <NumberField
                value={config.retryWait}
                min={0}
                max={600}
                suffix="s"
                onChange={(next) => update("retryWait", next)}
              />
            </Row>
          </Section>

          <Section title="Options HTTP">
            <Row
              title="Pipelining HTTP"
              hint="Envoie plusieurs requêtes sans attendre chaque réponse."
              value={config.enableHttpPipelining}
              engine={active?.enableHttpPipelining}
            >
              <Switch
                checked={config.enableHttpPipelining}
                onChange={(next) => update("enableHttpPipelining", next)}
                label="Pipelining HTTP"
              />
            </Row>
            <Row
              title="Keep-alive HTTP"
              hint="Garde la connexion ouverte entre deux requêtes."
              value={config.enableHttpKeepAlive}
              engine={active?.enableHttpKeepAlive}
            >
              <Switch
                checked={config.enableHttpKeepAlive}
                onChange={(next) => update("enableHttpKeepAlive", next)}
                label="Keep-alive HTTP"
              />
            </Row>
            <Row
              title="Reprise automatique"
              hint="Continue un fichier déjà partiellement téléchargé."
              value={config.continueDownload}
              engine={active?.continueDownload}
            >
              <Switch
                checked={config.continueDownload}
                onChange={(next) => update("continueDownload", next)}
                label="Reprise automatique"
              />
            </Row>
          </Section>
        </div>
      )}
    </div>
  );
}
