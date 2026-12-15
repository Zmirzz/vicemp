import { Title, Tools, Wizard, win, presets, recommend } from "./Controls";
import React, { useEffect, useState, useRef } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import {
  Star,
  RefreshCw,
  Copy,
  ArrowRight,
  Play,
  Plus,
  Lock,
  Signal,
  Radio,
  Trash2,
  FolderOpen,
  Search,
  Check,
  X,
  Terminal,
  Download,
  ChevronRight,
  Monitor,
  Sun,
  Moon,
} from "lucide-react";
import bay from "./bay.jpg";
import ocean from "./ocean-drive.jpg";
import GameSettings from "./GameSettings";
import logo from "../../../docs/branding/icon.png";
import "./main.css";

const api = (op, p = {}) => invoke("request", { op, p });
const local = "127.0.0.1:7788";
const ro = {
  Home: "Acasă",
  Servers: "Servere",
  Host: "Găzduire",
  Setup: "Configurare",
  Activity: "Activitate",
  "Welcome back,": "Bine ai revenit,",
  "Browse servers": "Caută servere",
  "Quick join": "Conectare rapidă",
  "My servers": "Serverele mele",
  Refresh: "Actualizează",
  "Jump back in": "Joacă din nou",
  "Last launch": "Ultima pornire",
  Reconnect: "Reconectare",
  "Start a local session": "Pornește o sesiune locală",
  "Host on this PC or invite players on your network.": "Joacă pe acest PC sau invită jucători din rețea.",
  "Set up a host": "Configurează un server",
  "All servers": "Toate serverele",
  "Runtime detected": "Versiune detectată",
  "Choose a runtime": "Alege o versiune",
  "Find LAN": "Caută în LAN",
  Add: "Adaugă",
  "Auto 30s": "Automat 30s",
  "Selected server": "Server selectat",
  "Password and public key": "Parolă și cheie publică",
  Join: "Conectare",
  "Dry run": "Verificare",
  "Player setup": "Configurare jucător",
  Profile: "Profil",
  "Display name": "Nume afișat",
  "Game folder": "Folderul jocului",
  "Auto-detect": "Detectare automată",
  Console: "Consolă",
  "Expected build for Quick join": "Versiune pentru conectare rapidă",
  Appearance: "Aspect",
  "Runtime manager": "Gestionare versiuni",
  "Install local ZIP": "Instalează arhiva ZIP",
  "Setup checks": "Verificări",
  "Host a server": "Găzduiește un server",
  "Allow network connections": "Permite conexiuni din rețea",
  "Host console": "Consolă server",
  Send: "Trimite",
  "Recent launches": "Porniri recente",
  "Clear history": "Șterge istoricul",
  "Import list": "Importă lista",
  "Export favorites": "Exportă favoritele",
  Close: "Închide",
  Favorites: "Favorite",
  "Has space": "Locuri libere",
  Unlocked: "Fără parolă",
  "My protocol": "Protocol compatibil",
  "Start server": "Pornește serverul",
  "Stop server": "Oprește serverul",
  "Search servers": "Caută servere",
  "Saved address": "Adresă salvată",
  "No response": "Fără răspuns",
  "Local network": "Rețea locală",
  Language: "Limbă",
  Avatar: "Avatar",
  Players: "Jucători",
  Address: "Adresă",
  online: "online",
  players: "jucători",
  "Join server?": "Te conectezi la server?",
};
const pages = ["Home", "Servers", "Host", "Setup", "Activity"];
const accents = ["#6edbd4", "#cab3ff", "#fac666", "#ff957c"];
const valid = (a) =>
  /^(?:[a-z0-9][a-z0-9.-]{0,252}|\[[a-f0-9:]+\]):\d{1,5}$/i.test(a) &&
  +a.split(":").pop() > 0 &&
  +a.split(":").pop() <= 65535;
const entry = (Address) => ({ Address, Favorite: false, Pin: "" });
const initial = {
  player: "Player",
  city: false,
  build: "b99f876b74d4a77f",
  console: "series-s",
  servers: [entry(local)],
  history: [],
  accent: "theme",
  light: false,
};
function load(data) {
  const p = { ...initial, game: data.detected.game, ...data.profile };
  if (!p.themeVersion && p.accent === "#ff957c") p.accent = "theme";
  p.themeVersion = 1;
  p.servers = p.servers ?? [];
  p.history = p.history ?? [];
  return p;
}
function Graph({ samples, tr }) {
  if (samples.length < 2) return null;
  const max = Math.max(1, ...samples);
  return (
    <div className="graph">
      {tr("Player count · replies", "Jucători · răspunsuri")} · {samples.length}
      <svg viewBox="0 0 220 36">
        <polyline
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          points={samples
            .map((v, i) => [(i * 220) / (samples.length - 1), 33 - (30 * v) / max].join(","))
            .join(" ")}
        />
      </svg>
    </div>
  );
}
function App({ data }) {
  const [comparison, compare] = useState(null);
  const [tools, manage] = useState(false),
    [wizard, guide] = useState(!data.test && (!data.profile || data.profile.setupDone === false)),
    [hw, machine] = useState(null),
    [preview, stage] = useState(null),
    [news, release] = useState(null),
    [directory, listings] = useState([]),
    [session, monitor] = useState(data.previous),
    [queued, queue] = useState(false);
  const [gameTab, setGameTab] = useState(null);
  const [p, setP] = useState(() => load(data)),
    [page, go] = useState("Home"),
    [message, msg] = useState(""),
    [busy, setBusy] = useState(false);
  const [address, setAddress] = useState(""),
    [selected, select] = useState(p.servers[0]?.Address || ""),
    [live, setLive] = useState({}),
    [lan, setLan] = useState([]);
  const [filter, filters] = useState({ sort: "Ping", search: "" }),
    [auto, automatic] = useState(false),
    [password, pass] = useState(""),
    [rt, runtime] = useState({}),
    [hash, digest] = useState("");
  const [log, output] = useState(""),
    [dialog, show] = useState(""),
    [hosting, running] = useState(false),
    [command, line] = useState(""),
    [host, setHost] = useState({
      name: p.preset?.name || "ViceMP Local",
      port: p.preset?.port || 7788,
      capacity: p.preset?.capacity || 32,
      share: false,
      password: "",
    });
  const [consoleText, consoleLog] = useState(""),
    [hardware, setHardware] = useState(""),
    [tracker, setTracker] = useState(""),
    [pending, waiting] = useState(null);
  const saves = useRef(Promise.resolve()),
    currentProfile = useRef(p),
    lock = useRef(false),
    secret = useRef("");
  const t = (text) => (p.lang === "ro" ? ro[text] || text : text);
  const mode = p.city ? "LarpCity" : "Vodka";
  const patch = (delta) => {
    const next = { ...currentProfile.current, ...(wizard ? { setupDone: false } : {}), ...delta };
    currentProfile.current = next;
    setP(next);
    saves.current = saves.current.then(() => api("save", next)).catch((e) => show(String(e)));
  };
  const job = async (fn) => {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      show(String(e));
    } finally {
      setBusy(false);
      lock.current = false;
    }
  };
  useEffect(() => {
    if (!message) return;
    let t = setTimeout(() => msg(""), 4400);
    return () => clearTimeout(t);
  }, [message]);
  const tr = (en, ro) => (p.lang === "ro" ? ro : en);
  const review = (x) => {
    if (
      !confirm(
        tr(
          "Switch player and replace the graphics draft for this runner?",
          "Schimbi jucătorul și înlocuiești modificările grafice nesalvate?",
        ),
      )
    )
      return;
    patch({ player: x.player, console: x.console, city: x.city });
    stage({ ...x });
    go("Setup");
    manage(false);
    setGameTab(true);
  };
  async function apply(op) {
    if (
      op === "rollback" &&
      !confirm(
        tr(
          "Restore the previous signed launcher on exit?",
          "Restaurezi versiunea semnată anterioară la închidere?",
        ),
      )
    )
      return;
    await api(op);
    queue(true);
    if (op === "rollback") patch({ autoUpdates: false });
  }
  async function check(auto) {
    const r = await api("news");
    release(r);
    if (auto && r.signed && r.newer && r.url) await apply("update");
  }
  async function track() {
    const feed = await api("tracker");
    setTracker(feed);
    const lines = feed.split(/\r?\n/).slice(1).join("\n");
    if (p.lastFeed && p.lastFeed !== lines)
      show(
        tr(
          "PortWatch listing changed. Check runtime compatibility.",
          "Datele PortWatch s-au schimbat. Verifică compatibilitatea.",
        ) +
          "\n" +
          feed,
      );
    patch({ lastFeed: lines.slice(0, 8000) });
  }
  useEffect(() => {
    api("machine")
      .then(machine)
      .catch((e) => machine({ error: String(e) }));
    if (data.test) return;
    if (data.recovered)
      show(
        tr(
          "Damaged profile archived. Loaded the last valid backup or defaults.",
          "Profilul deteriorat a fost arhivat. S-a folosit copia validă sau configurația implicită.",
        ),
      );
    if (p.autoUpdates) check(true).catch((e) => show(String(e)));
    if (p.track) track().catch((e) => show(String(e)));
    let polling = false;
    const tick = async () => {
      if (polling) return;
      polling = true;
      try {
        const state = await api("session");
        if (state) {
          monitor(state);
          if (!state.running) {
            await win("show");
            if (state.exit) go("Activity");
          }
        }
        const address = await api("link");
        if (address) {
          await win("show");
          waiting(address);
        }
      } catch (e) {
        msg(String(e));
      } finally {
        polling = false;
      }
    };
    tick();
    const timer = setInterval(tick, 1800);
    return () => clearInterval(timer);
  }, []);
  const inspect = () => api("runtime", { city: p.city, game: p.game }).then(runtime);
  useEffect(() => {
    digest("");
    inspect().catch((e) => show(String(e)));
  }, [p.city, p.game]);
  useEffect(() => {
    pass("");
    secret.current = "";
  }, [selected]);
  useEffect(() => {
    if (!auto) return;
    const t = setInterval(() => job(() => refresh()), 30000);
    return () => clearInterval(t);
  }, [auto, p.servers]);
  useEffect(() => {
    if (page !== "Host") return;
    let stopped = false;
    const tick = async () => {
      try {
        const yes = await api("host", { action: "status" });
        if (!stopped) running(yes);
        const out = await api("log", { kind: "server" });
        if (!stopped)
          consoleLog(
            out
              .replace(/\x1b\[[0-9;]*m/g, "")
              .split("\n")
              .slice(-36)
              .reverse()
              .join("\n"),
          );
      } catch {}
    };
    tick();
    const t = setInterval(tick, 2000);
    return () => {
      stopped = true;
      clearInterval(t);
    };
  }, [page]);
  const meta = (a) => directory.find((x) => x.Address === a);
  const all = [
    ...new Set([...p.servers.map((x) => x.Address), ...lan, ...directory.map((x) => x.Address)]),
  ].map((a) => ({ ...entry(a), ...meta(a), ...p.servers.find((x) => x.Address === a) }));
  const current = all.find((s) => s.Address === selected),
    status = live[selected];
  const online = all.filter((s) => live[s.Address]?.name);
  const rowChange = (a, changes) => {
    const saved = p.servers.some((s) => s.Address === a);
    if (!saved && p.servers.length >= 64)
      return show(tr("64 saved servers maximum", "Maximum 64 de servere salvate"));
    patch({
      servers: saved
        ? p.servers.map((s) => (s.Address === a ? { ...s, ...changes } : s))
        : [...p.servers, { ...entry(a), ...changes }],
    });
  };
  function pick(a) {
    select(a);
    go("Servers");
  }
  function add(value) {
    const a = value.trim().replace(/^vicemp:\/\/connect\//i, "");
    if (!valid(a))
      return show(
        tr(
          "Use host:port or vicemp://connect/host:port.",
          "Folosește gazdă:port sau vicemp://connect/gazdă:port.",
        ),
      );
    if (!p.servers.some((s) => s.Address === a) && p.servers.length >= 64)
      return show(tr("64 saved servers maximum", "Maximum 64 de servere salvate"));
    rowChange(a, {});
    setAddress("");
    filters({ sort: "Ping", search: "" });
    pick(a);
  }
  function visible(map) {
    return all
      .filter(({ Address: a, Favorite }) => {
        const s = map[a];
        return (
          (!filter.fav || Favorite) &&
          (!filter.space || s?.players < s?.capacity) &&
          (!filter.open || (s?.name && !s.locked)) &&
          (!filter.compat || s?.protocol_match) &&
          [a, s?.name, meta(a)?.title, meta(a)?.tags, meta(a)?.country]
            .join(" ")
            .toLowerCase()
            .includes(filter.search.toLowerCase())
        );
      })
      .sort(({ Address: a }, { Address: b }) =>
        filter.sort === "Players"
          ? (map[b]?.players ?? -1) - (map[a]?.players ?? -1)
          : filter.sort === "Address"
            ? a.localeCompare(b)
            : (map[a]?.rtt_ms ?? Infinity) - (map[b]?.rtt_ms ?? Infinity),
      );
  }
  const refresh = async (quick = false) => {
    const map = { ...live };
    for (let i = 0; i < p.servers.length; i += 6)
      await Promise.all(
        p.servers.slice(i, i + 6).map(async ({ Address: a }) => {
          try {
            const s = await api("query", { address: a });
            map[a] = { ...s, samples: [...(map[a]?.samples || []), s.players].slice(-30) };
          } catch (e) {
            map[a] = { error: String(e), samples: map[a]?.samples || [] };
          }
        }),
      );
    setLive(map);
    if (quick) {
      const choice = visible(map)
        .map((s) => s.Address)
        .filter((a) => {
          const s = map[a];
          return (
            p.servers.some((v) => v.Address === a) &&
            s?.protocol_match &&
            !s.locked &&
            s.players < s.capacity &&
            ["0000000000000000", p.build.toLowerCase()].includes(s.build)
          );
        })
        .sort((a, b) => map[a].rtt_ms - map[b].rtt_ms || map[b].players - map[a].players)[0];
      if (!choice)
        throw Error(
          tr(
            "No matching saved servers. Check filters, capacity and expected build.",
            "Niciun server compatibil. Verifică filtrele, capacitatea și versiunea.",
          ),
        );
      select(choice);
      waiting(choice);
    } else msg(tr("Saved servers refreshed", "Lista serverelor a fost actualizată"));
  };
  async function start(a, dry = false) {
    if (!a) return;
    if (
      !dry &&
      live[a]?.name &&
      (!live[a].protocol_match || !["0000000000000000", p.build.toLowerCase()].includes(live[a].build)) &&
      !confirm(tr("Protocol or build mismatch. Continue?", "Protocol sau versiune incompatibilă. Continui?"))
    )
      return;
    const server = p.servers.find((s) => s.Address === a);
    const result = await api("launch", {
      address: a,
      player: p.player,
      game: p.game,
      city: p.city,
      console: p.console,
      password: dry ? "" : secret.current,
      pin: server?.Pin || "",
      dry,
    });
    if (dry) return show(result);
    secret.current = "";
    pass("");
    monitor({ running: true, elapsed: 0 });
    if (p.tray) win("hide").catch((e) => show(String(e)));
    if (p.discord && p.discordId) api("presence", { id: p.discordId }).catch((e) => show(String(e)));
    msg(result);
    patch({
      history: [{ Address: a, Date: new Date().toLocaleString(), Runtime: mode }, ...p.history].slice(0, 30),
    });
  }
  function list(items) {
    return items.map(({ Address: a, Favorite: f }) => {
      const s = live[a];
      return (
        <div key={a} className={"row " + (selected === a && page === "Servers" ? "chosen" : "")}>
          <button
            className={"icon " + (f ? "gold" : "")}
            title={tr("Toggle favorite", "Adaugă sau scoate din favorite")}
            onClick={() => rowChange(a, { Favorite: !f })}
          >
            <Star fill={f ? "currentColor" : "none"} />
          </button>
          <button className="rowname" onClick={() => pick(a)}>
            <strong>{s?.name || meta(a)?.title || a}</strong>
            <small>
              {s?.name
                ? a
                : t(s?.error ? "No response" : lan.includes(a) ? "Local network" : "Saved address")}
            </small>
          </button>
          {s?.locked && <Lock size={15} />}
          <span>{s?.name ? s.players + " / " + s.capacity : "—"}</span>
          <small className={s?.name ? "mint" : ""}>{s?.name ? s.rtt_ms + " ms" : "—"}</small>
          <button className="icon" title={tr("Server details", "Detalii server")} onClick={() => pick(a)}>
            <ChevronRight />
          </button>
        </div>
      );
    });
  }
  const callHost = async (action, cmd = "") => {
    if (
      action === "start" &&
      host.share &&
      !window.confirm(
        tr(
          "Listen on all IPv4 interfaces? The server may be reachable outside your LAN.",
          "Asculți pe toate interfețele IPv4? Serverul poate fi accesibil din afara rețelei locale.",
        ),
      )
    )
      return;
    const yes = await api("host", { ...host, action, line: cmd });
    running(yes);
    line("");
    if (action === "start") {
      setHost({ ...host, password: "" });
      rowChange("127.0.0.1:" + host.port, {});
      msg(tr("Server started", "Server pornit"));
    }
  };
  const last = p.history[0]?.Address;
  const featured =
    online.find((s) => s.Favorite && s.Address !== last) || online.find((s) => s.Address !== last);
  const themeSwitch = (
    <button
      className="themeSwitch"
      title={p.light ? "After Hours" : "South Beach"}
      aria-label={p.light ? "After Hours" : "South Beach"}
      onClick={() => patch({ light: !p.light })}
    >
      {p.light ? <Moon /> : <Sun />}
    </button>
  );
  const home = () => (
    <>
      <section className="discover">
        <div className="cover">
          <img src={bay} alt="" />
          <span className="stamp">
            <Star fill="currentColor" size={14} />
            {last ? t("Last launch") : tr("Discover", "Descoperă")}
          </span>
          <h1 title={last || undefined}>
            {last ? (
              live[last]?.name || last
            ) : (
              <>
                ViceMP
                <br />
                {"Multiplayer"}
              </>
            )}
          </h1>
        </div>
        <button className="spotlight" onClick={() => (featured ? pick(featured.Address) : go("Host"))}>
          <img src={ocean} alt="" />
          <span>
            {featured ? tr("In the spotlight", "În prim-plan") : tr("Play together", "Joacă în grup")}　↗
          </span>
          <strong>{featured ? live[featured.Address].name : t("Start a local session")}</strong>
          <small>
            {featured ? featured.Address : t("Host on this PC or invite players on your network.")}
          </small>
        </button>
      </section>
      <section className="launchbar bar">
        <button className="primary" onClick={() => (last ? waiting(last) : go("Servers"))}>
          <Play fill="currentColor" />
          {t(last ? "Jump back in" : "Browse servers")}
        </button>
        {last && live[last]?.name ? (
          <span>
            {live[last].players} / {live[last].capacity} {t("players")}　·　{live[last].rtt_ms} ms
          </span>
        ) : (
          <span>
            {mode}　·　{p.console === "auto" ? "Auto" : p.console === "series-x" ? "Series X" : "Series S"}
          </span>
        )}
        <button className="flat" disabled={busy} onClick={() => job(() => refresh(true))}>
          {t("Quick join")}
        </button>
        <button className="flat" onClick={() => go("Servers")}>
          {t("All servers")} <ArrowRight />
        </button>
      </section>
      <div className="split dashboard">
        <section>
          <div className="heading">
            <h2>{t("My servers")}</h2>
            <button className="flat" onClick={() => job(() => refresh())}>
              <RefreshCw />
              {t("Refresh")}
            </button>
          </div>
          {list([...p.servers].sort((a, b) => Number(b.Favorite) - Number(a.Favorite)).slice(0, 5))}
          {!p.servers.length && <p>{tr("No saved addresses yet.", "Nicio adresă salvată.")}</p>}
        </section>
        <section>
          <div className="heading">
            <h2>{t("Setup")}</h2>
            <small>ViceMP · {data.version}</small>
          </div>
          <button className="runtime" onClick={() => go("Setup")}>
            <Monitor />
            <span>
              {mode}
              <small>{t(rt.available ? "Runtime detected" : "Choose a runtime")}</small>
            </span>
            <ChevronRight />
          </button>
          <div className="bar totals">
            <Signal />
            {online.length} online <i />
            {online.reduce((a, b) => a + live[b.Address].players, 0)} {t("players")}
          </div>
        </section>
      </div>
    </>
  );
  const browser = () => (
    <>
      <div className="heading">
        <h1>{t("Servers")}</h1>
        {p.directory && (
          <button
            onClick={() =>
              job(async () => {
                const rows = await api("directory", { url: p.directory });
                listings(rows);
                msg(rows.length + " " + t("Servers"));
              })
            }
          >
            {tr("Directory", "Director")}
          </button>
        )}
        <div className="bar">
          <button
            disabled={busy}
            onClick={() =>
              job(async () => {
                const found = await api("lan");
                setLan(found.map((s) => s.address));
                setLive({ ...live, ...Object.fromEntries(found.map((s) => [s.address, s])) });
                msg(found.length + tr(" local servers found", " servere locale găsite"));
              })
            }
          >
            <Radio />
            {t("Find LAN")}
          </button>
          <button disabled={busy} onClick={() => job(() => refresh())}>
            <RefreshCw />
            {t("Refresh")}
          </button>
          <button className="primary" disabled={busy} onClick={() => job(() => refresh(true))}>
            <Play />
            {t("Quick join")}
          </button>
        </div>
      </div>
      <div className="bar">
        <label className="search">
          <Search />
          <input
            placeholder={t("Search servers")}
            value={filter.search}
            onChange={(e) => filters({ ...filter, search: e.target.value })}
          />
        </label>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            add(address);
          }}
        >
          <input
            placeholder={tr("Host:port or join link", "Gazdă:port sau link de conectare")}
            value={address}
            onChange={(e) => setAddress(e.target.value)}
          />
          <button>
            <Plus />
            {t("Add")}
          </button>
        </form>
      </div>
      <div className="bar filters">
        {Object.entries({
          fav: "Favorites",
          space: "Has space",
          open: "Unlocked",
          compat: "My protocol",
        }).map(([k, label]) => (
          <label key={k}>
            <input
              type="checkbox"
              checked={!!filter[k]}
              onChange={() => filters({ ...filter, [k]: !filter[k] })}
            />
            {t(label)}
          </label>
        ))}
        <label>
          <input type="checkbox" checked={auto} onChange={() => automatic(!auto)} />
          {t("Auto 30s")}
        </label>
        <select value={filter.sort} onChange={(e) => filters({ ...filter, sort: e.target.value })}>
          {["Ping", "Players", "Address"].map((x) => (
            <option key={x} value={x}>
              {t(x)}
            </option>
          ))}
        </select>
      </div>
      <div className="split">
        <section>
          {list(visible(live))}
          {!visible(live).length && (
            <p>
              {tr(
                "No matches. Check filters or add a server.",
                "Niciun rezultat. Verifică filtrele sau adaugă un server.",
              )}
            </p>
          )}
        </section>
        {current && (
          <article>
            <small>{t("Selected server")}</small>
            <div className="serverBanner">
              <small>
                {/^[a-z]{2}$/i.test(current.country || "")
                  ? current.country
                      .toUpperCase()
                      .split("")
                      .map((c) => String.fromCodePoint(c.charCodeAt(0) + 127397))
                      .join("") +
                    " " +
                    current.country
                  : ""}{" "}
                {current.tags}
              </small>
              <h3>{status?.name || current.title || selected}</h3>
              {(status?.name || current.title) && selected}
            </div>
            {current.description && <p>{current.description}</p>}
            {status?.name && !status.protocol_match && (
              <p className="iniError">{tr("Protocol mismatch", "Protocol incompatibil")}</p>
            )}
            {status?.name && !["0000000000000000", p.build.toLowerCase()].includes(status.build) && (
              <p className="iniError">{tr("Different build", "Versiune diferită")}</p>
            )}
            <button
              onClick={() =>
                job(async () => {
                  try {
                    const result = await api("query", { address: selected });
                    setLive((old) => ({
                      ...old,
                      [selected]: {
                        ...result,
                        samples: [...(old[selected]?.samples || []), result.players].slice(-30),
                      },
                    }));
                  } catch (e) {
                    setLive((old) => ({
                      ...old,
                      [selected]: { error: String(e), samples: old[selected]?.samples || [] },
                    }));
                  }
                })
              }
            >
              {tr("Test connection", "Testează conexiunea")}
            </button>
            <pre>
              {status?.details ||
                status?.error ||
                tr(
                  "Refresh to see players and server details.",
                  "Actualizează pentru detalii despre server și jucători.",
                )}
            </pre>
            <Graph tr={tr} samples={status?.samples || []} />
            <details>
              <summary>{t("Password and public key")}</summary>
              <input
                type="password"
                autoComplete="off"
                placeholder={tr("Session password", "Parola sesiunii")}
                value={password}
                onChange={(e) => {
                  pass(e.target.value);
                  secret.current = e.target.value;
                }}
              />
              <input
                placeholder={tr(
                  "Pin public key (64 hex digits)",
                  "Cheie publică fixată (64 cifre hexazecimale)",
                )}
                maxLength={64}
                value={current.Pin || ""}
                onChange={(e) => rowChange(selected, { Pin: e.target.value })}
              />
            </details>
            <div className="bar">
              <button className="primary" onClick={() => job(() => start(selected))}>
                {t("Join")}
              </button>
              <button onClick={() => job(() => start(selected, true))}>{t("Dry run")}</button>
              <button
                className="icon"
                title={tr("Copy join link", "Copiază linkul")}
                onClick={() =>
                  job(async () => {
                    await navigator.clipboard.writeText("vicemp://connect/" + selected);
                    msg(tr("Link copied", "Link copiat"));
                  })
                }
              >
                <Copy />
              </button>
              <button
                className="icon"
                title={tr("Forget", "Elimină")}
                onClick={() => {
                  patch({ servers: p.servers.filter((s) => s.Address !== selected) });
                  setLan(lan.filter((a) => a !== selected));
                  select("");
                }}
              >
                <Trash2 />
              </button>
            </div>
          </article>
        )}
      </div>
    </>
  );
  const setup = () => (
    <>
      <h1 className="setupTabs">
        <button
          className={!tools && !gameTab ? "current" : ""}
          onClick={() => {
            manage(false);
            setGameTab(false);
          }}
        >
          {t("Player setup")}
        </button>
        <button
          data-game-tab
          className={!tools && gameTab ? "current" : ""}
          onClick={() => {
            manage(false);
            setGameTab(true);
          }}
        >
          {p.lang === "ro" ? "Setările jocului" : "Game settings"}
        </button>
        <button data-tools className={tools ? "current" : ""} onClick={() => manage(true)}>
          {tr("Launcher", "Aplicație")}
        </button>
        {!tools && gameTab && (
          <select
            aria-label="Runtime"
            value={mode}
            onChange={(e) => patch({ city: e.target.value === "LarpCity" })}
          >
            <option>Vodka</option>
            <option>LarpCity</option>
          </select>
        )}
      </h1>
      {tools && (
        <Tools
          {...{ p, patch, api, hw, job, tr, msg, news, check, apply, review }}
          wizard={() => guide(true)}
        />
      )}
      {!tools && !gameTab && (
        <div className="split even">
          <article>
            <h2>{t("Profile")}</h2>
            <label>
              {t("Display name")}
              <input value={p.player} maxLength={32} onChange={(e) => patch({ player: e.target.value })} />
            </label>
            <label>
              {t("Game folder")}
              <div className="bar">
                <input value={p.game} onChange={(e) => patch({ game: e.target.value })} />
                <button
                  title={tr("Browse", "Răsfoiește")}
                  onClick={() =>
                    job(async () => {
                      const game = await api("game");
                      if (game) patch({ game });
                    })
                  }
                >
                  <FolderOpen />
                </button>
              </div>
            </label>
            <button
              onClick={() =>
                job(async () => {
                  const d = await api("detect");
                  if (d.game) patch({ game: d.game });
                  else
                    show(
                      tr(
                        "No game folder detected. Browse to it manually.",
                        "Folderul jocului nu a fost găsit. Selectează-l manual.",
                      ),
                    );
                })
              }
            >
              {t("Auto-detect")}
            </button>
            <label>
              {t("Console")}
              <select value={p.console} onChange={(e) => patch({ console: e.target.value })}>
                <option value="series-s">Series S</option>
                <option value="series-x">Series X</option>
                <option value="auto">{tr("Use runtime settings", "Folosește setările programului")}</option>
              </select>
            </label>
            <label>
              {t("Expected build for Quick join")}
              <input value={p.build} maxLength={16} onChange={(e) => patch({ build: e.target.value })} />
            </label>
            <label>
              {t("Language")}
              <select value={p.lang || "en"} onChange={(e) => patch({ lang: e.target.value })}>
                <option value="en">English</option>
                <option value="ro">Română</option>
              </select>
            </label>
            <label>
              {t("Avatar")}
              <input
                type="file"
                accept="image/png,image/jpeg,image/webp"
                onChange={(e) => {
                  const f = e.target.files[0];
                  if (!f) return;
                  if (f.size > 8000000)
                    return show(tr("Choose an image under 8 MB.", "Alege o imagine sub 8 MB."));
                  job(async () => {
                    const image = await createImageBitmap(f);
                    const canvas = document.createElement("canvas");
                    canvas.width = canvas.height = 96;
                    const size = Math.min(image.width, image.height);
                    canvas
                      .getContext("2d")
                      .drawImage(
                        image,
                        (image.width - size) / 2,
                        (image.height - size) / 2,
                        size,
                        size,
                        0,
                        0,
                        96,
                        96,
                      );
                    image.close();
                    patch({ avatar: canvas.toDataURL("image/jpeg", 0.9) });
                  });
                }}
              />
            </label>
            {p.avatar && (
              <button onClick={() => patch({ avatar: null })}>
                {tr("Remove avatar", "Elimină avatarul")}
              </button>
            )}
            <h3>{t("Appearance")}</h3>
            <div className="bar">
              {themeSwitch}
              <button onClick={() => patch({ accent: "theme" })}>
                {p.light ? "South Beach" : "After Hours"}
                {p.accent === "theme" && <Check />}
              </button>
              {accents.map((color) => (
                <button
                  key={color}
                  title={color}
                  className="swatch"
                  style={{ background: color }}
                  onClick={() => patch({ accent: color })}
                >
                  {p.accent === color && <Check />}
                </button>
              ))}
            </div>
          </article>
          <article>
            <h2>{t("Runtime manager")}</h2>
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
            <p>
              {rt.available
                ? tr("Detected · ", "Detectat · ") + rt.active
                : tr("Install a trusted local ZIP.", "Instalează o arhivă ZIP locală de încredere.")}
            </p>
            {!!rt.choices?.length && (
              <label>
                {tr("Switch build or roll back", "Schimbă versiunea sau revino la cea anterioară")}
                <select
                  value={rt.active}
                  onChange={(e) => {
                    const version = e.target.value;
                    job(async () => {
                      await api("activate", { city: p.city, version });
                      await inspect();
                    });
                  }}
                >
                  {rt.choices.map((x) => (
                    <option key={x}>{x}</option>
                  ))}
                </select>
              </label>
            )}
            <input
              placeholder={tr("Expected SHA-256 (optional)", "SHA-256 așteptat (opțional)")}
              maxLength={64}
              value={hash}
              onChange={(e) => digest(e.target.value)}
            />
            <button
              disabled={busy}
              onClick={() =>
                job(async () => {
                  if (
                    !window.confirm(
                      tr(
                        "Only install trusted " + mode + " builds. Publisher signatures are not checked.",
                        "Instalează doar versiuni de încredere " +
                          mode +
                          ". Semnătura editorului nu este verificată.",
                      ),
                    )
                  )
                    return;
                  const done = await api("install", { city: p.city, hash });
                  if (done) {
                    digest("");
                    await inspect();
                    msg(tr("Runtime installed", "Versiune instalată"));
                  }
                })
              }
            >
              <Download />
              {t("Install local ZIP")}
            </button>
            <h3>{t("Setup checks")}</h3>
            {Object.entries({
              game: tr("Game executable", "Executabilul jocului"),
              available: mode,
              hook: "ScriptHook VI",
              client: tr("Client plugin", "Modul client"),
              server: "Server",
            }).map(([k, t]) => (
              <div className="check" key={k}>
                {t}
                {rt[k] ? <Check className="mint" /> : <X />}
              </div>
            ))}
            <div className="bar wrap">
              <button onClick={() => job(async () => setHardware(await api("hardware")))}>
                {tr("Hardware", "Componente")}
              </button>
              <button onClick={() => job(track)}>PortWatch</button>
            </div>
            <pre>{hardware}</pre>
            <pre>{tracker}</pre>
            <button onClick={() => job(async () => compare(await api("compare", { city: p.city })))}>
              {tr("Compare latest release", "Compară ultima versiune")}
            </button>
            {comparison?.city === p.city && comparison.active === rt.active && (
              <>
                <h3>
                  {mode} · {comparison.tag}
                </h3>
                {!comparison.packages.length && (
                  <p>{tr("No ZIP assets published", "Nu există arhive ZIP publicate")}</p>
                )}
                {comparison.packages.map((x) => (
                  <button key={x.name} disabled={!x.hash} title={x.hash} onClick={() => digest(x.hash)}>
                    {x.name} ·{" "}
                    {tr(
                      x.state,
                      {
                        active: "activă",
                        installed: "instalată",
                        unknown: "fără sumă de control",
                        different: "diferită",
                      }[x.state],
                    )}
                  </button>
                ))}
                <small>
                  {tr(
                    "Select an archive to fill its expected SHA-256. Install a matching local ZIP above.",
                    "Selectează arhiva pentru SHA-256, apoi instalează arhiva locală de mai sus.",
                  )}
                </small>
              </>
            )}
          </article>
        </div>
      )}
    </>
  );
  const hostingPage = () => (
    <>
      <h1>{t("Host a server")}</h1>
      <div className="split even">
        <article>
          <h2>{hosting ? tr("Running", "Pornit") : tr("Dedicated server", "Server dedicat")}</h2>
          {Object.entries({
            name: tr("Name", "Nume"),
            port: tr("UDP port", "Port UDP"),
            capacity: tr("Player limit", "Limită de jucători"),
            password: tr("Password (optional)", "Parolă (opțional)"),
          }).map(([k, t]) => (
            <label key={k}>
              {t}
              <input
                disabled={hosting}
                type={k === "password" ? "password" : k === "name" ? "text" : "number"}
                value={host[k]}
                onChange={(e) =>
                  setHost({
                    ...host,
                    [k]: e.target.type === "number" ? Number(e.target.value) : e.target.value,
                  })
                }
              />
            </label>
          ))}
          <label>
            <input
              disabled={hosting}
              type="checkbox"
              checked={host.share}
              onChange={() => setHost({ ...host, share: !host.share })}
            />
            {t("Allow network connections")}
          </label>
          <button
            onClick={() => {
              patch({ preset: { name: host.name, port: host.port, capacity: host.capacity } });
              msg(tr("Local host preset saved", "Configurația serverului a fost salvată"));
            }}
          >
            {tr("Save host preset", "Salvează configurația serverului")}
          </button>
          <p>
            {host.share
              ? tr("Listens on all IPv4 interfaces.", "Ascultă pe toate interfețele IPv4.")
              : tr(
                  "Localhost only. Closing ViceMP stops the host.",
                  "Doar local. Închiderea ViceMP oprește serverul.",
                )}
          </p>
          <button
            disabled={busy}
            className="primary"
            onClick={() => job(() => callHost(hosting ? "stop" : "start"))}
          >
            {t(hosting ? "Stop server" : "Start server")}
          </button>
        </article>
        <article>
          <h2>
            <Terminal /> {t("Host console")}
          </h2>
          <div className="bar wrap">
            {["status", "players", "resources", "help"].map((c) => (
              <button disabled={!hosting} key={c} onClick={() => job(() => callHost("command", c))}>
                {c}
              </button>
            ))}
          </div>
          <pre className="terminal">
            {consoleText || tr("Waiting for server output...", "Se așteaptă răspunsul serverului…")}
          </pre>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              job(() => callHost("command", command));
            }}
          >
            <input
              disabled={!hosting}
              value={command}
              onChange={(e) => line(e.target.value)}
              placeholder={tr("Server command", "Comandă server")}
            />
            <button disabled={!hosting}>{t("Send")}</button>
          </form>
        </article>
      </div>
    </>
  );
  const activity = () => (
    <>
      <h1>{t("Activity")}</h1>
      <div className="bar wrap">
        <button
          onClick={() =>
            job(async () => {
              const entries = await api("import");
              if (!entries.length) return;
              const fresh = [...new Set(entries)].filter((a) => !p.servers.some((s) => s.Address === a));
              if (fresh.length + p.servers.length > 64)
                throw Error(tr("64 saved servers maximum", "Maximum 64 de servere salvate"));
              if (
                window.confirm(
                  tr(
                    "Save " + fresh.length + " addresses? Only refresh trusted lists.",
                    "Salvezi " + fresh.length + " adrese? Actualizează doar liste de încredere.",
                  ),
                )
              ) {
                automatic(false);
                patch({ servers: [...p.servers, ...fresh.map(entry)] });
                go("Servers");
              }
            })
          }
        >
          {t("Import list")}
        </button>
        <button
          onClick={() =>
            job(async () =>
              show(
                tr("Saved to ", "Salvat în ") +
                  (await api(
                    "export",
                    p.servers.filter((s) => s.Favorite).map((s) => s.Address),
                  )),
              ),
            )
          }
        >
          {t("Export favorites")}
        </button>
        {["client", "server", "launch"].map((kind) => (
          <button
            key={kind}
            onClick={() => job(async () => output(await api("log", { kind, city: p.city })))}
          >
            {tr(kind + " log", "Jurnal " + kind)}
          </button>
        ))}
      </div>
      {log && <pre className="terminal">{log}</pre>}
      <div className="heading">
        <h2>{t("Recent launches")}</h2>
        <button className="flat" onClick={() => patch({ history: [] })}>
          {t("Clear history")}
        </button>
      </div>
      {!p.history.length && (
        <p>
          {tr(
            "No launches yet. Launch history records requests, not confirmed connections.",
            "Nicio pornire. Istoricul înregistrează cererile de pornire, fără a confirma conectarea.",
          )}
        </p>
      )}
      {p.history.map((h, i) => (
        <button className="history" key={i} onClick={() => add(h.Address)}>
          {h.Address}
          <small>
            {h.Runtime} · {h.Date}
          </small>
          <ChevronRight />
        </button>
      ))}
      <p>
        {tr("Portable folder", "Folder portabil")} · {data.portable}
      </p>
    </>
  );
  return (
    <div
      lang={p.lang || "en"}
      className={"shell " + (p.light ? "light" : "")}
      style={accents.includes(p.accent) ? { "--accent": p.accent, "--ink": "#131930" } : undefined}
    >
      <Title playing={session?.running}>
        <div className="brand">
          <img width="38" height="38" src={logo} alt="" />
          ViceMP
        </div>
        <nav>
          {pages.map((name) => {
            return (
              <button key={name} onClick={() => go(name)} className={name === page ? "active" : ""}>
                {name === "Home" ? tr("Discover", "Descoperă") : t(name)}
              </button>
            );
          })}
        </nav>
        <div className="spacer" />
        {themeSwitch}
        <button className="profile" onClick={() => go("Setup")}>
          {p.avatar?.startsWith("data:image/jpeg;base64,") ? (
            <img src={p.avatar} width="36" height="36" style={{ borderRadius: "50%" }} />
          ) : (
            <b>{p.player.slice(0, 1).toUpperCase() || "?"}</b>
          )}
          <span>{p.player || "Player"}</span>
        </button>
      </Title>
      <main>
        {queued && (
          <p className="notice">
            {tr(
              "Verified launcher queued. Close ViceMP to apply it.",
              "Versiune verificată. Închide ViceMP pentru instalare.",
            )}
          </p>
        )}
        {session?.running && (
          <div className="notice">
            {mode} · {session.elapsed}s ·{" "}
            {session.line ||
              tr("Runner active · waiting for session data", "Program activ · se așteaptă datele sesiunii")}
          </div>
        )}
        {session?.exit || session?.interrupted ? (
          <div className="notice bar wrap">
            {session.interrupted
              ? tr("Previous session was interrupted", "Sesiunea precedentă a fost întreruptă")
              : tr("Runner exited with code ", "Cod de ieșire ") + session.exit}
            <button
              onClick={() =>
                job(async () => {
                  go("Activity");
                  output(await api("log", { kind: "launch" }));
                })
              }
            >
              {tr("View log", "Vezi jurnalul")}
            </button>
            <button
              onClick={() => {
                go("Setup");
                manage(false);
                setGameTab(false);
              }}
            >
              {tr("Repair setup", "Verifică instalarea")}
            </button>
            {p.history[0] && <button onClick={() => waiting(p.history[0].Address)}>{t("Reconnect")}</button>}
            <button
              onClick={() => {
                monitor(null);
                api("dismiss").catch((e) => show(String(e)));
              }}
            >
              <X />
            </button>
          </div>
        ) : null}
        {page === "Home" && news && (
          <details className="notice">
            <summary>
              ViceMP {news.version} · {tr("Patch notes", "Noutăți")}
            </summary>
            <pre>{news.notes}</pre>
          </details>
        )}
        {{ Home: home, Servers: browser, Host: hostingPage, Setup: setup, Activity: activity }[page]()}
        {gameTab !== null &&
          [false, true].map((city) => (
            <div key={String(city)} hidden={tools || !gameTab || page !== "Setup" || city !== p.city}>
              <GameSettings
                suggested={recommend(hw)}
                preview={preview?.city === city ? preview : null}
                city={city}
                api={api}
                lang={p.lang}
                notify={msg}
              />
            </div>
          ))}
      </main>
      {wizard && (
        <Wizard
          {...{ p, patch, api, rt, hw, tr, job }}
          finish={(choice, missing) => {
            patch({ setupDone: true });
            guide(false);
            manage(false);
            if (choice) {
              stage({ city: p.city, graphics: presets[choice] });
              setGameTab(true);
              go("Setup");
            } else if (missing) {
              setGameTab(false);
              go("Setup");
            }
          }}
        />
      )}
      {(message || busy) && <div className="toast">{busy ? tr("Working…", "Se procesează…") : message}</div>}
      {(dialog || pending) && (
        <div className="overlay">
          <article role="dialog">
            <h2>{pending ? t("Join server?") : "ViceMP"}</h2>
            <pre>{pending || dialog}</pre>
            <div className="bar">
              {pending && (
                <button
                  className="primary"
                  onClick={() => {
                    const a = pending;
                    waiting(null);
                    secret.current = "";
                    pass("");
                    job(() => start(a));
                  }}
                >
                  {t("Join")} {mode}
                </button>
              )}
              <button
                onClick={() => {
                  show("");
                  waiting(null);
                }}
              >
                {t("Close")}
              </button>
            </div>
          </article>
        </div>
      )}
    </div>
  );
}
async function boot() {
  const d = await api("init");
  createRoot(document.querySelector("#root")).render(<App data={d} />);
  if (d.test) {
    await new Promise((resolve) => setTimeout(resolve, 700));
    if (d.profile?.player === "MigrationTest") {
      if (
        !document.querySelector(".profile")?.textContent.includes("MigrationTest") ||
        !document.querySelector(".row .gold") ||
        !document.querySelector(".rowname")?.textContent.includes(local)
      ) {
        throw Error("Legacy profile or favorite missing");
      }
    }
    for (const selector of [".cover img", ".spotlight img"]) {
      if (!document.querySelector(selector)?.naturalWidth) throw Error("Missing artwork " + selector);
    }
    const shell = document.querySelector(".shell");
    if (
      getComputedStyle(shell).backgroundColor !==
      (d.profile?.light ? "rgb(243, 245, 248)" : "rgb(16, 18, 34)")
    )
      throw Error("Incorrect theme");
    if (document.querySelector("header").scrollWidth > shell.clientWidth) throw Error("Navigation overflow");
    for (const button of document.querySelectorAll("nav button")) {
      button.click();
      await new Promise((resolve) => setTimeout(resolve, 150));
      if (!document.querySelector("main h1")) throw Error("Missing view");
    }
    if (document.querySelectorAll("nav button").length !== 5) throw Error("UI incomplete");
    if (!document.querySelector(".brand img")?.naturalWidth) throw Error("Missing ViceMP logo");
    document.querySelectorAll("nav button")[3].click();
    await new Promise((resolve) => setTimeout(resolve, 150));
    document.querySelector("[data-game-tab]").click();
    for (let i = 0; i < 40 && document.querySelectorAll(".prefsGrid").length !== 2; i++)
      await new Promise((resolve) => setTimeout(resolve, 100));
    for (const [runner, count] of [
      ["Vodka", 30],
      ["LarpCity", 35],
    ]) {
      const panel = document.querySelector('[data-runner="' + runner + '"]');
      if (panel?.querySelectorAll(".prefsGrid select").length !== count)
        throw Error("Missing picture settings for " + runner);
    }
    document.querySelector("[data-tools]").click();
    await new Promise((resolve) => setTimeout(resolve, 200));
    if (!document.querySelector(".utilities")) throw Error("Missing launcher controls");
    document.querySelector(".utilities article > button").click();
    await new Promise((resolve) => setTimeout(resolve, 200));
    if (!document.querySelector(".wizard")) throw Error("Missing setup wizard");
    const result = await api("check");
    await invoke("test_done", { report: "PASS: React views, Tauri IPC. " + result });
  }
}
boot().catch((e) => {
  document.body.textContent = String(e);
  invoke("test_done", { report: "FAIL: " + String(e) });
});
