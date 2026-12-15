import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Minus, Square, X } from "lucide-react";
import catalog from "./settings.json";
export const win = (action) => invoke("window_action", { action });
export function Title({ page, children, playing }) {
  return (
    <header
      onMouseDown={(e) => {
        if (e.button === 0 && !e.target.closest("button")) win("drag");
      }}
    >
      <span>{page}</span>
      <div className="bar">
        {children}
        <div className="controls">
          <button aria-label="Minimize" onClick={() => win("min")}>
            <Minus />
          </button>
          <button aria-label="Maximize" onClick={() => win("max")}>
            <Square />
          </button>
          <button aria-label="Close" onClick={() => win(playing ? "hide" : "close")}>
            <X />
          </button>
        </div>
      </div>
    </header>
  );
}
export const presets = {
  performance: { upscaler_mode: "performance", frame_rate: "30" },
  balanced: { upscaler_mode: "balanced", frame_rate: "40" },
  quality: { upscaler_mode: "quality", frame_rate: "60" },
};
export function recommend(hw) {
  if (!hw?.gpus?.length) return null;
  const mb = Math.max(...hw.gpus.map((x) => x.mb));
  return mb >= 12288 && hw.ram >= 24000
    ? "quality"
    : mb >= 8192 && hw.ram >= 15000
      ? "balanced"
      : "performance";
}
function Machine({ hw, tr }) {
  return (
    <>
      <h3>{tr("Hardware", "Componente")}</h3>
      {hw?.gpus?.map((g, i) => (
        <p key={i}>
          {g.name} · {(g.mb / 1024).toFixed(1)} GiB VRAM
        </p>
      ))}
      <p>{hw?.ram ? (hw.ram / 1024).toFixed(1) + " GiB RAM" : hw?.error || "…"}</p>
      {recommend(hw) && (
        <small>
          {tr("Suggested starting point", "Punct de plecare sugerat")} · {recommend(hw)} ·{" "}
          {tr("estimate only", "estimare")}
        </small>
      )}
    </>
  );
}
export function Wizard({ p, patch, api, rt, hw, finish, tr, job }) {
  const [step, next] = useState(0),
    [choice, choose] = useState("");
  const mode = p.city ? "LarpCity" : "Vodka";
  const checks = [
    [tr("Game", "Joc"), rt.game],
    [mode, rt.available],
    ["ScriptHook VI", rt.hook],
    ["Client", rt.client],
    ["Server", rt.server],
  ];
  return (
    <div className="overlay wizard">
      <article role="dialog">
        <small>VICEMP　 /　0{step + 1}　—　03</small>
        <h2>
          {
            [
              tr("Welcome to ViceMP", "Bun venit în ViceMP"),
              tr("Choose your graphics", "Alege grafica"),
              tr("Ready to play?", "Ești gata de joc?"),
            ][step]
          }
        </h2>
        {step === 0 && (
          <>
            <div className="bar">
              {["en", "ro"].map((l) => (
                <button
                  key={l}
                  className={(p.lang || "en") === l ? "primary" : ""}
                  onClick={() => patch({ lang: l })}
                >
                  {l === "ro" ? "Română" : "English"}
                </button>
              ))}
            </div>
            <label>
              {tr("Display name", "Nume afișat")}
              <input value={p.player} maxLength={32} onChange={(e) => patch({ player: e.target.value })} />
            </label>
            <div className="bar">
              {["Vodka", "LarpCity"].map((x) => (
                <button
                  key={x}
                  className={x === mode ? "primary" : ""}
                  onClick={() => patch({ city: x === "LarpCity" })}
                >
                  {x}
                </button>
              ))}
            </div>
            <p>{p.game || tr("No game folder detected", "Folderul jocului nu a fost găsit")}</p>
            <button
              onClick={() =>
                job(async () => {
                  let game = await api("game");
                  if (game) patch({ game });
                })
              }
            >
              {tr("Choose folder", "Alege folderul")}
            </button>
          </>
        )}
        {step === 1 && (
          <>
            <Machine hw={hw} tr={tr} />
            <label>
              {tr("Graphics preset", "Presetare grafică")}
              <select value={choice} onChange={(e) => choose(e.target.value)}>
                <option value="">{tr("Keep current settings", "Păstrează setările")}</option>
                {Object.entries(presets).map(([k, v]) => (
                  <option key={k} value={k}>
                    {k} · {v.frame_rate} FPS {recommend(hw) === k ? "★" : ""}
                  </option>
                ))}
              </select>
            </label>
            <p>
              {tr(
                "Review upscaling and frame cap in Game settings before saving.",
                "Verifică scalarea și limita FPS în Setările jocului înainte de salvare.",
              )}
            </p>
          </>
        )}
        {step === 2 && (
          <>
            {checks.map(([name, ok]) => (
              <div key={name} className="check">
                {name}
                <strong>{ok ? "✓" : tr("Check setup", "Verifică")}</strong>
              </div>
            ))}
            {!rt.available && (
              <p>
                {tr(
                  "Install a trusted local ZIP in Player setup.",
                  "Instalează o arhivă ZIP locală de încredere în Configurare jucător.",
                )}
              </p>
            )}
          </>
        )}
        <div className="bar">
          <button onClick={() => (step ? next(step - 1) : finish(null, false))}>
            {step ? tr("Back", "Înapoi") : tr("Skip", "Omite")}
          </button>
          <button
            className="primary"
            onClick={() => (step < 2 ? next(step + 1) : finish(choice, !checks.every((x) => x[1])))}
          >
            {step < 2
              ? tr("Continue", "Continuă")
              : choice
                ? tr("Review preset", "Verifică presetarea")
                : tr("Finish", "Finalizează")}
          </button>
        </div>
      </article>
    </div>
  );
}
export function Tools({ p, patch, api, hw, job, tr, msg, wizard, news, check, apply, review }) {
  const [name, setName] = useState(""),
    [cache, setCache] = useState(null);
  const mode = p.city ? "LarpCity" : "Vodka";
  const refresh = async (action = "") => {
    if (action) {
      if (
        !confirm(
          tr("Change the portable cache for ", "Modifici memoria cache portabilă pentru ") + mode + "?",
        )
      )
        return;
      await api("cache", { city: p.city, action });
    }
    setCache(await api("cache", { city: p.city }));
  };
  const profiles = p.profiles || [];
  const toggle = (key, label) => (
    <label>
      <input type="checkbox" checked={!!p[key]} onChange={() => patch({ [key]: !p[key] })} />
      {label}
    </label>
  );
  return (
    <div className="split even utilities">
      <article>
        <h2>{tr("Player & graphics profiles", "Profiluri de joc și grafică")}</h2>
        <p>
          {p.player} · {mode} · {p.console}
        </p>
        <div className="bar">
          <input
            maxLength={28}
            placeholder={tr("Profile name", "Nume profil")}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
          <button
            disabled={!name.trim() || profiles.length >= 12 || profiles.some((x) => x.name === name.trim())}
            onClick={() =>
              job(async () => {
                let { values } = await api("settings", { city: p.city });
                const defs = p.city ? catalog.city : catalog.vodka;
                const graphics = Object.fromEntries(
                  Object.entries(defs)
                    .filter(([, d]) => d.group === "picture")
                    .map(([k, d]) => [k, d.values.includes(values[k]) ? values[k] : "default"]),
                );
                patch({
                  profiles: [
                    ...profiles,
                    { name: name.trim(), city: p.city, player: p.player, console: p.console, graphics },
                  ],
                });
                setName("");
                msg(tr("Saved current on-disk settings", "Setările de pe disc au fost salvate"));
              })
            }
          >
            {tr("Save", "Salvează")}
          </button>
        </div>
        {profiles.map((x) => (
          <div key={x.name} className="check">
            <button onClick={() => review(x)}>
              {x.name} · {x.city ? "LarpCity" : "Vodka"}
            </button>
            <button
              onClick={() => {
                if (confirm(tr("Delete profile?", "Ștergi profilul?")))
                  patch({ profiles: profiles.filter((y) => y !== x) });
              }}
            >
              <X />
            </button>
          </div>
        ))}
        <p>
          {tr(
            "Select a profile to switch player and preview graphics before saving.",
            "Alege un profil pentru a schimba jucătorul și a verifica grafica înainte de salvare.",
          )}
        </p>
        <button onClick={wizard}>{tr("Run setup wizard", "Pornește configurarea")}</button>
        <Machine hw={hw} tr={tr} />
        <h3>{mode} · Cache</h3>
        <button onClick={() => job(() => refresh())}>
          {tr("Measure disk usage", "Calculează spațiul ocupat")}
        </button>
        {cache && (
          <>
            <p>
              {(cache.active / 1048576).toFixed(1)} MiB · {tr("Backup", "Copie")}{" "}
              {(cache.backup / 1048576).toFixed(1)} MiB
            </p>
            <div className="bar wrap">
              {cache.live && !cache.old && (
                <button onClick={() => job(() => refresh("archive"))}>
                  {tr("Archive cache", "Arhivează")}
                </button>
              )}
              {cache.old && !cache.live && (
                <button onClick={() => job(() => refresh("restore"))}>{tr("Restore", "Restaurează")}</button>
              )}
              {cache.old && (
                <button onClick={() => job(() => refresh("delete"))}>
                  {tr("Delete backup permanently", "Șterge definitiv copia")}
                </button>
              )}
            </div>
          </>
        )}
      </article>
      <article>
        <h2>{tr("Desktop", "Integrare Windows")}</h2>
        {toggle("tray", tr("Hide to tray during play", "Ascunde în zona de notificări în timpul jocului"))}
        <button
          onClick={() =>
            job(async () => {
              const enable = !p.links;
              if (
                confirm(
                  tr(
                    "Change the Windows link handler for this account?",
                    "Modifici asocierea linkurilor pentru acest cont Windows?",
                  ),
                )
              )
                patch({ links: await api("links", { enable }) });
            })
          }
        >
          {p.links ? tr("Unregister", "Dezactivează") : tr("Register", "Înregistrează")} vicemp://
        </button>
        <label>
          Discord Application ID
          <input
            value={p.discordId || ""}
            maxLength="20"
            onChange={(e) => patch({ discordId: e.target.value.replace(/\D/g, "") })}
          />
        </label>
        {toggle(
          "discord",
          tr("Discord presence during play (requires ID)", "Activitate Discord în joc (necesită ID)"),
        )}
        <label>
          {tr("Server directory · HTTPS JSON", "Director de servere · HTTPS JSON")}
          <input
            placeholder="https://…"
            value={p.directory || ""}
            onChange={(e) => patch({ directory: e.target.value })}
          />
        </label>
        <h3>{tr("Updates & patch notes", "Actualizări și noutăți")}</h3>
        {toggle(
          "autoUpdates",
          tr(
            "Install verified ViceMP releases on exit",
            "Instalează versiunile ViceMP verificate la închidere",
          ),
        )}
        {toggle("track", tr("Check PortWatch on startup", "Verifică PortWatch la pornire"))}
        <div className="bar wrap">
          <button onClick={() => job(() => check(false))}>
            {tr("Check releases", "Verifică versiunile")}
          </button>
          {news?.newer && news.signed && (
            <button onClick={() => job(() => apply("update"))}>
              {tr("Install on exit", "Instalează la închidere")}
            </button>
          )}
          {news?.backup && news.signed && (
            <button onClick={() => job(() => apply("rollback"))}>
              {tr("Roll back", "Revino la versiunea anterioară")}
            </button>
          )}
        </div>
        {news && (
          <>
            <p>
              ViceMP {news.version} ·{" "}
              {news.signed
                ? tr("Signed installation", "Instalare semnată")
                : tr(
                    "Unsigned installation. Updates disabled.",
                    "Instalare nesemnată. Actualizări dezactivate.",
                  )}
            </p>
            <pre>{news.notes}</pre>
          </>
        )}
      </article>
    </div>
  );
}
