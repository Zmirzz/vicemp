import { presets } from "./Controls";
import React, { useEffect, useState } from "react";
import { RefreshCw, Search, Save, RotateCcw } from "lucide-react";
import catalog from "./settings.json";

export default function GameSettings({ city, api, lang, notify, suggested, preview }) {
  const mode = city ? "LarpCity" : "Vodka";
  const defs = city ? catalog.city : catalog.vodka;
  const [file, setFile] = useState(null),
    [draft, setDraft] = useState({}),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false);
  const [group, tab] = useState("picture"),
    [search, find] = useState("");
  const tr = (en, ro) => (lang === "ro" ? ro : en);
  const dirty = Object.keys(draft).length;
  async function sync(save = false) {
    if (
      !save &&
      dirty &&
      !window.confirm(tr("Discard unsaved changes?", "Renunți la modificările nesalvate?"))
    )
      return;
    setBusy(true);
    setError("");
    try {
      const response = await api(
        "settings",
        save ? { city, original: file.original, changes: draft } : { city },
      );
      setFile(response);
      setDraft({});
      if (save) notify(mode + " · " + tr("Game settings saved", "Setările jocului au fost salvate"));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    sync();
  }, []);
  const values = file?.values || {};
  const chosen = (key) => draft[key] ?? values[key] ?? "default";
  function change(key, value) {
    setDraft((old) => {
      const next = { ...old, [key]: value };
      if (value === (values[key] ?? "default")) delete next[key];
      return next;
    });
  }
  useEffect(() => {
    if (preview && file) setDraft(preview.graphics);
  }, [preview, !!file]);
  const query = search.toLowerCase().trim();
  const entries = Object.entries(defs).filter(([key, d]) =>
    query
      ? (key + " " + d.label + " " + d.ro).toLowerCase().includes(query)
      : group === "configured"
        ? chosen(key) !== "default" || key in draft
        : d.group === group,
  );
  const configured = Object.keys(defs).filter((k) => chosen(k) !== "default").length;
  return (
    <section className="gamePrefs" data-runner={mode}>
      <div className="prefsHead">
        <div>
          <h2>
            {mode} <span> / settings.ini</span>
          </h2>
          <small title={file?.path}>
            {city ? "portable\\larpcity" : "portable"}\\data\\7952987A\\settings.ini
          </small>
        </div>
        <button onClick={() => sync()} disabled={busy}>
          <RefreshCw />
          {tr("Reload", "Reîncarcă")}
        </button>
      </div>
      <p>
        {file && !file.exists
          ? tr("Your first save creates this portable file. ", "Prima salvare creează fișierul portabil. ")
          : ""}
        {tr(
          "Close the game before saving. Default lets the runner choose.",
          "Închide jocul înainte de salvare. Valoarea implicită este aleasă de program.",
        )}
      </p>
      <div className="bar wrap">
        <small>{tr("Preview preset", "Verifică presetarea")}</small>
        {Object.entries(presets).map(([k, v]) => (
          <button
            key={k}
            disabled={!file || busy}
            title={v.upscaler_mode + " · " + v.frame_rate + " FPS"}
            onClick={() => Object.entries(v).forEach(([key, value]) => change(key, value))}
          >
            {suggested === k ? "★ " : ""}
            {tr(k, { performance: "Performanță", balanced: "Echilibrat", quality: "Calitate" }[k])} ·{" "}
            {v.frame_rate}
          </button>
        ))}
      </div>
      <div className="prefsTools">
        <div className="bar">
          {[
            ["picture", tr("Picture", "Imagine")],
            ["untested", tr("Untested", "Netestate")],
            ["configured", tr("Configured", "Configurate") + " · " + configured],
          ].map(([k, label]) => (
            <button
              key={k}
              className={group === k && !query ? "current" : ""}
              onClick={() => {
                tab(k);
                find("");
              }}
            >
              {label}
            </button>
          ))}
        </div>
        <label className="search">
          <Search />
          <input
            placeholder={tr("Search all settings", "Caută în toate setările")}
            type="search"
            value={search}
            onChange={(e) => find(e.target.value)}
          />
        </label>
      </div>
      {group === "untested" && !query && (
        <p>
          {tr(
            "The effect of these options has not been verified.",
            "Efectul acestor opțiuni nu a fost verificat.",
          )}
        </p>
      )}
      {error && (
        <p className="iniError" role="alert">
          {error}
        </p>
      )}
      {file && (
        <div className="prefsGrid">
          {entries.map(([key, d]) => {
            const val = chosen(key);
            const existing = values[key];
            return (
              <label
                key={key}
                title={tr(d.about, d.ro + " · " + d.values.join(" / "))}
                className={key in draft ? "modified" : ""}
              >
                <span>
                  {tr(d.label, d.ro)}
                  <small>
                    {d.group === "untested" && group !== "untested" ? "⚠ " : ""}
                    {key}
                  </small>
                </span>
                <select disabled={busy} value={val} onChange={(e) => change(key, e.target.value)}>
                  <option value="default">{tr("Default", "Implicit")}</option>
                  {existing !== undefined && existing !== "default" && !d.values.includes(existing) && (
                    <option value={existing}>
                      {existing} ({tr("current", "actual")})
                    </option>
                  )}
                  {d.values.map((v) => (
                    <option key={v} value={v}>
                      {v}
                    </option>
                  ))}
                </select>
              </label>
            );
          })}
        </div>
      )}
      {file && !entries.length && <p>{tr("No matching settings.", "Nu există rezultate.")}</p>}
      <div className="prefsSave">
        <small>{dirty ? dirty + " " + tr("unsaved", "nesalvate") : mode}</small>
        <button disabled={busy || !dirty} onClick={() => setDraft({})}>
          <RotateCcw />
          {tr("Discard", "Renunță")}
        </button>
        <button className="primary" disabled={busy || !dirty} onClick={() => sync(true)}>
          <Save />
          {tr("Save game settings", "Salvează setările")}
        </button>
      </div>
    </section>
  );
}
