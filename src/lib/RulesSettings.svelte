<script lang="ts">
  // Einstellungen → Regeln: Bedingungen (alle/eine) und Aktionen je Regel,
  // Reihenfolge, Ausführen auf den Posteingang, Protokoll. Regeln laufen
  // nach jedem Abgleich für neue Nachrichten im Posteingang. Konto ist eine
  // Bedingung (#143): ohne sie gilt die Regel für alle Konten.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { folderLabel, fullDate } from "./format";
  import Icon from "./Icon.svelte";

  let rules = $state<api.Rule[]>([]);
  let accounts = $state<api.Account[]>([]);
  let folders = $state<Record<string, api.Folder[]>>({});
  let labels = $state<api.Label[]>([]);
  let log = $state<api.RuleLogEntry[]>([]);
  let selectedId = $state<string | null>(null);
  let draft = $state<api.Rule | null>(null);
  let busy = $state(false);
  let confirmDelete = $state(false);
  let error = $state("");
  let info = $state("");

  const FIELDS: { id: api.RuleField; label: string }[] = [
    { id: "account", label: "Konto ist" },
    { id: "from", label: "Absender enthält" },
    { id: "to", label: "Empfänger enthält" },
    { id: "subject", label: "Betreff enthält" },
    { id: "text", label: "Text enthält" },
    { id: "folder", label: "Ordner ist" },
    { id: "label", label: "hat Label" },
    { id: "unread", label: "ist ungelesen" },
    { id: "read", label: "ist gelesen" },
    { id: "spamScore", label: "Spam-Score (Kopfzeile)" },
    { id: "virus", label: "Virus erkannt (Kopfzeile)" },
  ];
  // Feature 37: Spam-Score als „Kopfzeile|Vergleich|Zahl“ in `value`.
  const SPAM_HEADERS = ["X-Spam-Status", "X-Spam-Score", "X-Spam-Level"];
  const VIRUS_HEADERS = ["X-Virus-Status"];
  type ScoreOp = "ge" | "le" | "eq";
  function scoreParts(v: string): { header: string; op: ScoreOp; num: string } {
    const [header = "", op = "ge", num = ""] = v.split("|");
    return { header, op: (["ge", "le", "eq"].includes(op) ? op : "ge") as ScoreOp, num };
  }
  function setScore(i: number, part: "header" | "op" | "num", val: string) {
    if (!draft) return;
    const p = { ...scoreParts(draft.conditions[i]!.value), [part]: val.replace(/\|/g, "") };
    draft.conditions[i]!.value = `${p.header}|${p.op}|${p.num}`;
  }
  const ACTIONS: { id: api.RuleAction["kind"]; label: string }[] = [
    { id: "markRead", label: "Als gelesen markieren" },
    { id: "label", label: "Label setzen" },
    { id: "spam", label: "Als Spam (in den Spam-Ordner)" },
    { id: "move", label: "In Ordner verschieben" },
  ];

  // Konten der Regel (Konto-Bedingungen, bei alten Regeln `accountId`);
  // leer = alle Konten.
  function scopeOf(r: api.Rule): string[] {
    const v = r.conditions.filter((c) => c.field === "account").map((c) => c.value);
    if (r.accountId && !v.includes(r.accountId)) v.push(r.accountId);
    return v;
  }
  const scope = $derived(draft ? scopeOf(draft) : []);
  // Wählbare Ordner je Konto, auf die Konten der Regel beschränkt.
  const folderGroups = $derived(
    accounts
      .filter((a) => scope.length === 0 || scope.includes(a.id))
      .map((a) => ({ account: a, folders: (folders[a.id] ?? []).filter((f) => f.selectable) }))
      .filter((g) => g.folders.length > 0),
  );
  const firstFolder = () => folderGroups[0]?.folders[0];
  const accountOfFolder = (id: number) =>
    Object.entries(folders).find(([, l]) => l.some((f) => f.id === id))?.[0] ?? null;

  // Verschieben braucht genau das Konto des Zielordners (#143): Konto-
  // Bedingungen darauf setzen.
  function pinAccountFor(folderId: number) {
    if (!draft) return;
    const acc = accountOfFolder(folderId);
    if (!acc) return;
    const others = draft.conditions.filter((c) => c.field !== "account");
    draft.conditions = [{ field: "account", value: acc }, ...others];
    delete draft.accountId;
  }

  function blank(): api.Rule {
    return {
      id: "",
      name: "",
      enabled: true,
      match: "all",
      conditions: [{ field: "from", value: "" }],
      actions: [{ kind: "markRead" }],
    };
  }

  function edit(r: api.Rule | null) {
    selectedId = r?.id ?? null;
    draft = r ? structuredClone($state.snapshot(r)) as api.Rule : blank();
    confirmDelete = false;
    error = "";
    info = "";
  }

  async function load() {
    try {
      [rules, accounts, labels, log] = await Promise.all([api.rulesList(), api.listAccounts(), api.labelsList(), api.rulesLog()]);
      const pairs = await Promise.all(accounts.map(async (a) => [a.id, await api.listFolders(a.id)] as const));
      folders = Object.fromEntries(pairs);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  onMount(async () => {
    await load();
    edit(rules[0] ?? null);
  });

  function setField(i: number, field: api.RuleField) {
    if (!draft) return;
    const used = scopeOf(draft);
    const v =
      field === "account"
        ? (accounts.find((a) => !used.includes(a.id))?.id ?? accounts[0]?.id ?? "")
        : field === "folder"
        ? String(firstFolder()?.id ?? "")
        : field === "label"
          ? (labels[0]?.keyword ?? "")
          : field === "spamScore"
            ? "X-Spam-Status|ge|5"
            : field === "virus"
              ? "X-Virus-Status"
              : "";
    draft.conditions[i] = { field, value: v };
  }

  function setAction(i: number, kind: api.RuleAction["kind"]) {
    if (!draft) return;
    draft.actions[i] =
      kind === "label"
        ? { kind, keyword: labels[0]?.keyword ?? "" }
        : kind === "move"
          ? { kind, folderId: firstFolder()?.id ?? 0 }
          : { kind };
    const a = draft.actions[i];
    if (a?.kind === "move" && a.folderId) pinAccountFor(a.folderId);
  }

  function setMoveFolder(i: number, folderId: number) {
    if (!draft) return;
    draft.actions[i] = { kind: "move", folderId };
    pinAccountFor(folderId);
  }

  async function run(f: () => Promise<unknown>, done: string) {
    busy = true;
    error = "";
    info = "";
    try {
      await f();
      info = done;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!draft) return;
    const d = $state.snapshot(draft) as api.Rule;
    await run(async () => {
      const saved = await api.rulesSave(d);
      await load();
      edit(rules.find((r) => r.id === saved.id) ?? saved);
    }, "Regel gespeichert.");
  }

  async function remove() {
    if (!draft?.id) return;
    if (!confirmDelete) {
      confirmDelete = true;
      return;
    }
    const id = draft.id;
    await run(async () => {
      await api.rulesDelete(id);
      await load();
      edit(rules[0] ?? null);
    }, "Regel gelöscht.");
  }

  async function move(id: string, up: boolean) {
    await run(async () => {
      await api.rulesReorder(id, up);
      await load();
    }, "Reihenfolge geändert.");
  }

  // Auf die Posteingänge aller Konten der Regel (ohne Konto-Bedingung: alle).
  async function runInbox() {
    if (!draft) return;
    const s = scopeOf(draft);
    const targets = accounts
      .filter((a) => s.length === 0 || s.includes(a.id))
      .map((a) => ({ acc: a.id, inbox: (folders[a.id] ?? []).find((f) => f.specialUse === "inbox") }))
      .filter((t): t is { acc: string; inbox: api.Folder } => !!t.inbox);
    if (targets.length === 0) {
      error = "Kein Posteingang gefunden.";
      return;
    }
    busy = true;
    error = "";
    info = "";
    try {
      const r = { rules: 0, messages: 0, errors: 0 };
      for (const t of targets) {
        const x = await api.rulesRun(t.acc, t.inbox.id);
        r.rules += x.rules;
        r.messages += x.messages;
        r.errors += x.errors;
      }
      info = `Angewendet: ${r.messages} ${r.messages === 1 ? "Nachricht" : "Nachrichten"} durch ${r.rules} ${r.rules === 1 ? "Regel" : "Regeln"}.`;
      if (r.errors > 0) info += ` ${r.errors} Fehler – siehe Protokoll.`;
      log = await api.rulesLog();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  const accountName = (id: string) => accounts.find((a) => a.id === id)?.name ?? "–";
  const scopeLabel = (r: api.Rule) => {
    const s = scopeOf(r);
    return s.length === 0 ? "Alle Konten" : s.map(accountName).join(", ");
  };
</script>

<div class="md">
  <div class="md-list">
    <h2 class="sr-only" id="regeln-titel">Regeln</h2>
    <ol class="rules" aria-labelledby="regeln-titel">
      {#each rules as r, i (r.id)}
        <li class:sel={selectedId === r.id}>
          <button type="button" class="rule" aria-current={selectedId === r.id ? "true" : undefined} onclick={() => edit(r)}>
            <b>{r.name}</b>
            <small>{scopeLabel(r)}{r.enabled ? "" : " · aus"}</small>
          </button>
          <span class="order">
            <button type="button" class="iconbtn" aria-label={`${r.name} früher prüfen`} disabled={busy || i === 0} onclick={() => move(r.id, true)}>
              <Icon name="chevronUp" size="s" />
            </button>
            <button type="button" class="iconbtn" aria-label={`${r.name} später prüfen`} disabled={busy || i === rules.length - 1} onclick={() => move(r.id, false)}>
              <Icon name="chevronDown" size="s" />
            </button>
          </span>
        </li>
      {/each}
    </ol>
    {#if rules.length === 0}<p class="hint pad">Noch keine Regeln.</p>{/if}
    <div class="md-foot">
      <button type="button" class="iconbtn" aria-label="Neue Regel" title="Neue Regel" disabled={busy || accounts.length === 0} onclick={() => edit(null)} data-testid="regel-neu">
        <Icon name="plus" />
      </button>
    </div>
  </div>

  <div class="md-detail">
    {#if draft}
      <form onsubmit={save} aria-label="Regel bearbeiten">
        <label>Name <input bind:value={draft.name} maxlength="100" required data-testid="regel-name" /></label>
        <div class="row2">
          <p class="scope" data-testid="regel-konten">Gilt für: <b>{scopeLabel(draft)}</b></p>
          <label class="check"><input type="checkbox" bind:checked={draft.enabled} /> Aktiv</label>
        </div>

        <fieldset>
          <legend>Wenn</legend>
          <label>Zutreffen müssen
            <select bind:value={draft.match} data-testid="regel-match">
              <option value="all">alle Bedingungen</option>
              <option value="any">mindestens eine Bedingung</option>
            </select>
          </label>
          <p class="hint">Ohne Bedingung „Konto ist“ gilt die Regel für alle Konten. Konto-Bedingungen grenzen immer ein, auch bei „mindestens eine Bedingung“.</p>
          {#each draft.conditions as c, i (i)}
            <div class="line">
              <select value={c.field} aria-label={`Bedingung ${i + 1}`} onchange={(e) => setField(i, e.currentTarget.value as api.RuleField)}>
                {#each FIELDS as f (f.id)}<option value={f.id}>{f.label}</option>{/each}
              </select>
              {#if c.field === "account"}
                <select bind:value={c.value} aria-label={`Konto zu Bedingung ${i + 1}`} data-testid="bedingung-konto">
                  {#each accounts as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
                </select>
              {:else if c.field === "folder"}
                <select bind:value={c.value} aria-label={`Ordner zu Bedingung ${i + 1}`}>
                  {#each folderGroups as g (g.account.id)}
                    <optgroup label={g.account.name}>
                      {#each g.folders as f (f.id)}<option value={String(f.id)}>{folderLabel(f)}</option>{/each}
                    </optgroup>
                  {/each}
                </select>
              {:else if c.field === "label"}
                <select bind:value={c.value} aria-label={`Label zu Bedingung ${i + 1}`}>
                  {#each labels as l (l.keyword)}<option value={l.keyword}>{l.name}</option>{/each}
                </select>
              {:else if c.field === "spamScore"}
                <span class="grow"></span>
              {:else if c.field === "virus"}
                <input bind:value={c.value} list="virus-kopfzeilen" maxlength="64" aria-label={`Kopfzeile zu Bedingung ${i + 1}`} data-testid="virus-kopfzeile" />
              {:else if c.field !== "unread" && c.field !== "read"}
                <input bind:value={c.value} maxlength="200" aria-label={`Text zu Bedingung ${i + 1}`} data-testid="bedingung-wert" />
              {:else}
                <span class="grow"></span>
              {/if}
              <button type="button" class="iconbtn" aria-label={`Bedingung ${i + 1} entfernen`} disabled={draft.conditions.length <= 1} onclick={() => draft!.conditions.splice(i, 1)}>
                <Icon name="minus" size="s" />
              </button>
            </div>
            {#if c.field === "spamScore"}
              {@const sp = scoreParts(c.value)}
              <div class="line sub" data-testid="score-zeile">
                <input
                  value={sp.header}
                  list="spam-kopfzeilen"
                  maxlength="64"
                  aria-label={`Kopfzeile zu Bedingung ${i + 1}`}
                  oninput={(e) => setScore(i, "header", e.currentTarget.value)}
                  data-testid="score-kopfzeile"
                />
                <select value={sp.op} aria-label={`Vergleich zu Bedingung ${i + 1}`} onchange={(e) => setScore(i, "op", e.currentTarget.value)} data-testid="score-vergleich">
                  <option value="ge">mindestens</option>
                  <option value="le">höchstens</option>
                  <option value="eq">genau</option>
                </select>
                <input
                  class="num"
                  type="number"
                  step="0.1"
                  min="-1000"
                  max="1000"
                  value={sp.num}
                  aria-label={`Score zu Bedingung ${i + 1}`}
                  oninput={(e) => setScore(i, "num", e.currentTarget.value)}
                  data-testid="score-wert"
                />
              </div>
            {/if}
          {/each}
          <button type="button" class="small secondary" disabled={draft.conditions.length >= 10} onclick={() => draft!.conditions.push({ field: "subject", value: "" })}>+ Bedingung</button>
          <datalist id="spam-kopfzeilen">{#each SPAM_HEADERS as h (h)}<option value={h}></option>{/each}</datalist>
          <datalist id="virus-kopfzeilen">{#each VIRUS_HEADERS as h (h)}<option value={h}></option>{/each}</datalist>
          {#if draft.conditions.some((c) => c.field === "spamScore" || c.field === "virus")}
            <p class="hint" data-testid="score-hinweis">
              Ausgewertet wird die oberste Kopfzeile dieses Namens (vom Mailserver gesetzt). Der Score wird als Zahl,
              als <code>score=</code>/<code>hits=</code> oder als Anzahl <code>*</code> gelesen.
            </p>
          {/if}
        </fieldset>

        <fieldset>
          <legend>Dann</legend>
          {#each draft.actions as a, i (i)}
            <div class="line">
              <select value={a.kind} aria-label={`Aktion ${i + 1}`} onchange={(e) => setAction(i, e.currentTarget.value as api.RuleAction["kind"])}>
                {#each ACTIONS as x (x.id)}<option value={x.id}>{x.label}</option>{/each}
              </select>
              {#if a.kind === "label"}
                <select bind:value={a.keyword} aria-label={`Label zu Aktion ${i + 1}`}>
                  {#each labels as l (l.keyword)}<option value={l.keyword}>{l.name}</option>{/each}
                </select>
              {:else if a.kind === "move"}
                <select
                  value={a.folderId}
                  aria-label={`Zielordner zu Aktion ${i + 1}`}
                  aria-describedby="verschieben-hinweis"
                  onchange={(e) => setMoveFolder(i, Number(e.currentTarget.value))}
                >
                  {#each accounts as acc (acc.id)}
                    {@const fl = (folders[acc.id] ?? []).filter((f) => f.selectable)}
                    {#if fl.length > 0}
                      <optgroup label={acc.name}>
                        {#each fl as f (f.id)}<option value={f.id}>{folderLabel(f)}</option>{/each}
                      </optgroup>
                    {/if}
                  {/each}
                </select>
              {:else}
                <span class="grow"></span>
              {/if}
              <button type="button" class="iconbtn" aria-label={`Aktion ${i + 1} entfernen`} disabled={draft.actions.length <= 1} onclick={() => draft!.actions.splice(i, 1)}>
                <Icon name="minus" size="s" />
              </button>
            </div>
          {/each}
          <button type="button" class="small secondary" disabled={draft.actions.length >= 5} onclick={() => draft!.actions.push({ kind: "markRead" })}>+ Aktion</button>
          {#if draft.actions.some((a) => a.kind === "move")}
            <p class="hint" id="verschieben-hinweis" data-testid="verschieben-hinweis">
              Verschieben geht nur innerhalb eines Kontos: Die Regel gilt deshalb nur für das Konto des Zielordners
              (Bedingung „Konto ist“ wird gesetzt).
            </p>
          {/if}
          {#if labels.length === 0}<p class="hint">Labels legst du an einer Nachricht über den Knopf „Labels“ an.</p>{/if}
        </fieldset>

        <div class="actions">
          <button type="submit" disabled={busy} data-testid="regel-speichern">Speichern</button>
          {#if draft.id}
            <button type="button" class="secondary" disabled={busy} onclick={runInbox} data-testid="regel-anwenden">{scope.length === 1 ? "Jetzt auf Posteingang anwenden" : "Jetzt auf die Posteingänge anwenden"}</button>
            <button type="button" class="danger" disabled={busy} onclick={remove}>{confirmDelete ? "Wirklich löschen" : "Löschen …"}</button>
          {/if}
        </div>
      </form>
    {/if}
    {#if info}<p class="info" role="status">{info}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}

    <section class="log" aria-labelledby="protokoll-titel">
      <h3 id="protokoll-titel">Protokoll</h3>
      {#if log.length === 0}<p class="hint">Noch keine Ausführung.</p>{/if}
      <ul>
        {#each log.slice(0, 30) as e, i (i)}
          <li class:err={!!e.error}>
            <span>{fullDate(e.at)}</span>
            <span>{e.rule} · {accountName(e.accountId)} · {e.trigger === "new" ? "neue Nachrichten" : "von Hand"}</span>
            <span>{e.messages} {e.messages === 1 ? "Nachricht" : "Nachrichten"}{e.error ? ` · Fehler: ${e.error}` : ""}</span>
          </li>
        {/each}
      </ul>
    </section>
  </div>
</div>

<style>
  .scope {
    margin: 0;
    align-self: center;
  }
  .line input.num {
    flex: 0 0 80px;
    width: 80px;
  }
  .line.sub {
    padding-left: var(--sp-4);
  }
  .md {
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: minmax(0, 1fr);
    /* Füllt genau die Resthöhe des Einstellungsdialogs; Liste und Detail
     * scrollen jeweils innen, die Knopfleiste unter der Liste bleibt
     * sichtbar (Bugfix 34, wie Issue #93). */
    flex: 1 1 0;
    min-height: 260px;
  }
  .md-list {
    border-right: 1px solid var(--line);
    background: var(--bg-sidebar);
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .md-detail {
    min-height: 0;
    overflow-y: auto;
    padding: var(--sp-4) var(--sp-5);
    display: grid;
    align-content: start;
    gap: var(--sp-3);
    min-width: 0;
  }
  .md-foot {
    border-top: 1px solid var(--line);
    padding: var(--sp-1) var(--sp-2);
  }
  .pad {
    padding: 0 var(--sp-3);
  }
  ol.rules {
    list-style: none;
    margin: 0;
    padding: var(--sp-2);
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: grid;
    align-content: start;
    gap: 2px;
  }
  ol.rules li {
    display: flex;
    align-items: center;
    border-radius: var(--radius-s);
  }
  ol.rules li.sel {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .rule {
    all: unset;
    flex: 1;
    min-width: 0;
    display: grid;
    padding: 6px var(--sp-2);
    cursor: pointer;
  }
  .rule:focus-visible {
    outline: 2px solid var(--focus);
  }
  .rule small {
    color: inherit;
    opacity: 0.8;
  }
  .order {
    display: flex;
  }
  li.sel .order :global(.iconbtn) {
    color: var(--on-accent);
  }
  form {
    display: grid;
    gap: var(--sp-3);
    max-width: 560px;
  }
  .row2 {
    display: flex;
    gap: var(--sp-4);
    align-items: end;
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
  }
  .line input,
  .line select:nth-child(2) {
    flex: 1;
    min-width: 0;
  }
  .grow {
    flex: 1;
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .log h3 {
    margin: var(--sp-2) 0;
    font-size: var(--fs-base);
  }
  .log ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .log li {
    display: grid;
    grid-template-columns: 130px 1fr auto;
    gap: var(--sp-2);
  }
  .log li.err {
    color: var(--danger);
  }
</style>
