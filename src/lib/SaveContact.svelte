<script lang="ts">
  // „Kontakt speichern“ aus dem Kopf einer Nachricht: vorausgefülltes
  // Formular, Prüfung auf vorhandene Kontakte mit derselben Adresse
  // (Dublette) und Angebot, den vorhandenen zu aktualisieren.
  // Name und Adresse stammen aus der Nachricht (fremde Eingabe); geprüft
  // und gespeichert wird im Kern.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { showToast } from "./toast.svelte";

  let {
    name,
    email,
    onclose,
  }: {
    /** Anzeigename aus der Nachricht (kann leer sein). */
    name: string;
    email: string;
    onclose: () => void;
  } = $props();

  // Vorbelegung: letzter Teil des Namens als Nachname.
  function split(n: string): [string, string] {
    const parts = n.trim().split(/\s+/).filter(Boolean);
    if (parts.length === 0) return ["", ""];
    const last = parts.pop() ?? "";
    return parts.length === 0 ? [last, ""] : [parts.join(" "), last];
  }

  let given = $state("");
  let family = $state("");
  let org = $state("");
  let phone = $state("");
  let address = $state("");
  let books = $state<api.DavCollection[]>([]);
  let bookId = $state<number | null>(null);
  let matches = $state<api.ContactMatch[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let error = $state("");

  onMount(async () => {
    [given, family] = split(name && name !== email ? name : "");
    address = email;
    try {
      const all = await api.davListCollections();
      books = all.filter((c) => c.kind === "addressbook" && c.enabled);
      bookId = books[0]?.id ?? null;
      matches = await api.davContactsWithEmail(email);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      loading = false;
    }
  });

  function input(): api.ContactInput {
    return {
      given: given.trim(),
      family: family.trim(),
      org: org.trim(),
      emails: address.trim() ? [{ kind: "other", value: address.trim() }] : [],
      phones: phone.trim() ? [{ kind: "cell", value: phone.trim() }] : [],
      note: "",
    };
  }

  function done(text: string, outcome: api.Outcome) {
    const extra = api.outcomeText(outcome);
    showToast(extra ? `${text} ${extra}` : text);
    onclose();
  }

  async function create() {
    if (bookId === null) return;
    busy = true;
    error = "";
    try {
      const r = await api.davSaveContact(bookId, null, input());
      done(`Kontakt „${[given, family].join(" ").trim() || address}“ gespeichert.`, r.outcome);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  /** Vorhandenen Kontakt ergänzen: leere Felder füllen, neue Nummer anhängen. */
  async function update(m: api.ContactMatch) {
    busy = true;
    error = "";
    try {
      const item = await api.davItem(m.id);
      if (item.kind !== "contact" || !item.server) throw "Der Kontakt kann gerade nicht geändert werden.";
      if (item.mine) throw "Für diesen Kontakt ist ein Konflikt offen. Bitte zuerst unter Kontakte lösen.";
      const s = item.server;
      const p = phone.trim();
      const merged: api.ContactInput = {
        given: s.given || given.trim(),
        family: s.family || family.trim(),
        org: s.org || org.trim(),
        emails: s.emails,
        phones: p && !s.phones.some((x) => x.value === p) ? [...s.phones, { kind: "cell", value: p }] : s.phones,
        note: s.note,
      };
      const r = await api.davSaveContact(m.collectionId, m.id, merged);
      done(`Kontakt „${m.name}“ aktualisiert.`, r.outcome);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      onclose();
    }
  }
</script>

<div class="modal-backdrop" role="presentation">
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="kontakt-titel" tabindex="-1" onkeydown={key} data-testid="kontakt-speichern">
    <h2 id="kontakt-titel">Kontakt speichern</h2>
    {#if loading}
      <p class="hint" role="status">Wird geladen …</p>
    {:else if books.length === 0}
      <p class="hint" data-testid="kein-adressbuch">
        Es gibt noch kein Adressbuch. Unter Einstellungen → Kalender &amp; Kontakte ein DAV-Konto hinzufügen oder
        „Kalender und Adressbuch nur auf diesem Gerät“ einschalten.
      </p>
      <div class="actions"><button type="button" class="secondary" onclick={onclose}>Schließen</button></div>
    {:else}
      {#if matches.length > 0}
        <div class="warning" role="status" data-testid="dublette">
          {#each matches as m (m.id)}
            <p>
              Es gibt bereits einen Kontakt mit dieser Adresse: <strong>{m.name}</strong> ({m.collection}).
            </p>
            <button type="button" class="small" disabled={busy} onclick={() => update(m)} data-testid="dublette-aktualisieren">
              Bestehenden Kontakt aktualisieren
            </button>
          {/each}
        </div>
      {/if}
      <form onsubmit={(e) => { e.preventDefault(); create(); }}>
        <div class="pair2">
          <!-- svelte-ignore a11y_autofocus -->
          <label>Vorname <input bind:value={given} maxlength="200" autofocus data-testid="kontakt-vorname" /></label>
          <label>Nachname <input bind:value={family} maxlength="200" data-testid="kontakt-nachname" /></label>
        </div>
        <label>E-Mail <input type="email" bind:value={address} maxlength="254" data-testid="kontakt-email" /></label>
        <label>Organisation <input bind:value={org} maxlength="200" /></label>
        <label>Telefon <input bind:value={phone} maxlength="100" /></label>
        <label>
          Adressbuch
          <select bind:value={bookId} data-testid="kontakt-adressbuch">
            {#each books as b (b.id)}
              <option value={b.id}>{b.name}</option>
            {/each}
          </select>
        </label>
        {#if error}<p class="error" role="alert">{error}</p>{/if}
        <div class="actions">
          <button type="submit" class:secondary={matches.length > 0} disabled={busy || bookId === null || (!given.trim() && !family.trim() && !org.trim())} data-testid="kontakt-anlegen">
            {matches.length > 0 ? "Trotzdem neu anlegen" : "Speichern"}
          </button>
          <button type="button" class="secondary" onclick={onclose}>Abbrechen</button>
        </div>
      </form>
    {/if}
  </div>
</div>

<style>
  .pair2 {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
  }
  .warning {
    display: grid;
    gap: var(--sp-2);
  }
  .warning p {
    margin: 0;
  }
</style>
