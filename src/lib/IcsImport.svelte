<script lang="ts">
  // „Als Termin importieren“ für Kalenderanhänge (.ics, text/calendar).
  // Gelesen wird die Datei nur im Kern (Grenzen, nichts ausgeführt); hier
  // erscheint nur die Vorschau als Text. Einladungen an dieses Konto lassen
  // sich zu- oder absagen; bei Zusage landet der Termin im gewählten
  // Kalender (Vorauswahl aus den Einstellungen).
  import { onMount } from "svelte";
  import * as api from "./api";
  import { whenLabel } from "./caldates";
  import { showToast } from "./toast.svelte";

  let {
    accountId,
    messageId,
    index,
    onclose,
  }: { accountId: string; messageId: number; index: number; onclose: () => void } = $props();

  let preview = $state<api.IcsPreview | null>(null);
  let calendars = $state<api.DavCollection[]>([]);
  let calendarId = $state<number | null>(null);
  let picked = $state<Record<number, boolean>>({});
  let loading = $state(true);
  let busy = $state(false);
  let error = $state("");

  onMount(async () => {
    try {
      const [p, all] = await Promise.all([api.icsPreview(accountId, messageId, index), api.davListCollections()]);
      preview = p;
      calendars = all.filter((c) => c.kind === "calendar" && c.enabled && !c.readonly);
      calendarId =
        p.inviteCalendar !== null && calendars.some((c) => c.id === p.inviteCalendar)
          ? p.inviteCalendar
          : (calendars[0]?.id ?? null);
      picked = Object.fromEntries(p.events.map((e) => [e.index, true]));
    } catch (e) {
      error = api.errorText(e);
    } finally {
      loading = false;
    }
  });

  const selected = $derived(preview ? preview.events.filter((e) => picked[e.index]).map((e) => e.index) : []);
  const invitation = $derived(!!preview?.invitedAs && !preview.cancelled && preview.events.length === 1);
  const calendarName = $derived(calendars.find((c) => c.id === calendarId)?.name ?? "");

  async function importNow() {
    if (calendarId === null || selected.length === 0) return;
    busy = true;
    error = "";
    try {
      const r = await api.icsImport(accountId, messageId, index, calendarId, selected);
      const n = r.imported === 1 ? "Ein Termin" : `${r.imported} Termine`;
      showToast(
        `${n} in „${calendarName}“ übernommen.` +
          (r.queued > 0 ? " Server nicht erreichbar: vorgemerkt, wird automatisch gesendet." : ""),
      );
      onclose();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function respond(r: api.InviteResponse) {
    if (r !== "declined" && calendarId === null) return;
    busy = true;
    error = "";
    try {
      const res = await api.inviteRespond(accountId, messageId, index, r, r === "declined" ? null : calendarId);
      const what = { accepted: "Zusage", tentative: "Vorbehaltliche Zusage", declined: "Absage" }[r];
      const lock = res.encrypted ? " (verschlüsselt)" : "";
      const stored = res.stored ? ` Termin in „${calendarName}“ gespeichert.` : "";
      const queued = res.stored === "queued" ? " Server nicht erreichbar: vorgemerkt." : "";
      showToast(`${what} an den Organisator im Postausgang${lock}.${stored}${queued}`);
      onclose();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  function status(s: string): string {
    return (
      { accepted: "zugesagt", declined: "abgesagt", tentative: "vorbehaltlich", "needs-action": "offen", delegated: "delegiert" } as Record<string, string>
    )[s] ?? s;
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      onclose();
    }
  }
</script>

<div class="modal-backdrop" role="presentation">
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="ics-titel" tabindex="-1" onkeydown={key} data-testid="ics-dialog">
    <h2 id="ics-titel">{invitation ? "Einladung" : "Termine importieren"}</h2>
    {#if loading}
      <p class="hint" role="status">Kalenderdatei wird gelesen …</p>
    {:else if !preview}
      <p class="error" role="alert" data-testid="ics-fehler">{error || "Die Kalenderdatei kann nicht gelesen werden."}</p>
      <div class="actions"><button type="button" class="secondary" onclick={onclose}>Schließen</button></div>
    {:else}
      {#if preview.cancelled}
        <p class="warning" role="status" data-testid="ics-abgesagt">Der Organisator hat diesen Termin abgesagt. Er wird nicht übernommen.</p>
      {/if}
      {#if preview.skipped > 0}
        <p class="hint">{preview.skipped === 1 ? "Ein Termin war" : `${preview.skipped} Termine waren`} nicht lesbar und {preview.skipped === 1 ? "wird" : "werden"} übersprungen.</p>
      {/if}
      <ul class="events" aria-label="Termine in der Datei">
        {#each preview.events as e (e.index)}
          <li data-testid="ics-termin">
            {#if !invitation && !preview.cancelled}
              <input
                type="checkbox"
                bind:checked={picked[e.index]}
                aria-label={`„${e.summary || "Termin"}“ übernehmen`}
                data-testid="ics-auswahl"
              />
            {/if}
            <div class="ev">
              <strong>{e.summary || "(ohne Titel)"}</strong>
              <span>{whenLabel(e)}{e.recurring ? " · wiederkehrend" : ""}</span>
              {#if e.location}<span>Ort: {e.location}</span>{/if}
              {#if e.organizer}<span>Organisator: {e.organizer.name || e.organizer.email}</span>{/if}
              {#if e.attendees.length > 0}
                <details>
                  <summary>{e.attendees.length + e.moreAttendees} Teilnehmer</summary>
                  <ul class="people">
                    {#each e.attendees as a (a.email)}
                      <li>{a.name ? `${a.name} <${a.email}>` : a.email} – {status(a.status)}</li>
                    {/each}
                    {#if e.moreAttendees > 0}<li>und {e.moreAttendees} weitere</li>{/if}
                  </ul>
                </details>
              {/if}
              {#if e.existing.length > 0}
                <span class="hint" data-testid="ics-vorhanden">Schon im Kalender: {e.existing.map((x) => x.collection).join(", ")} (wird aktualisiert)</span>
              {/if}
            </div>
          </li>
        {/each}
      </ul>

      {#if !preview.cancelled}
        {#if calendars.length === 0}
          <p class="hint" data-testid="kein-kalender">
            Es gibt noch keinen Kalender. Unter Einstellungen → Kalender &amp; Kontakte ein DAV-Konto hinzufügen oder
            „Kalender und Adressbuch nur auf diesem Gerät“ einschalten.
          </p>
        {:else}
          <label>
            {invitation ? "Bei Zusage speichern in" : "Kalender"}
            <select bind:value={calendarId} data-testid="ics-kalender">
              {#each calendars as c (c.id)}
                <option value={c.id}>{c.name}</option>
              {/each}
            </select>
          </label>
        {/if}
        {#if invitation}
          <p class="hint">
            Die Antwort geht an den Organisator {preview.events[0]?.organizer?.email}, wie jede Nachricht über den
            Postausgang, verschlüsselt, wenn sein Schlüssel vorliegt.
          </p>
        {/if}
      {/if}

      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        {#if invitation}
          <button type="button" disabled={busy || calendarId === null} onclick={() => respond("accepted")} data-testid="ics-zusagen">Zusagen</button>
          <button type="button" class="secondary" disabled={busy || calendarId === null} onclick={() => respond("tentative")} data-testid="ics-vielleicht">Vielleicht</button>
          <button type="button" class="danger" disabled={busy} onclick={() => respond("declined")} data-testid="ics-absagen">Absagen</button>
        {:else if !preview.cancelled}
          <button type="button" disabled={busy || calendarId === null || selected.length === 0} onclick={importNow} data-testid="ics-importieren">
            {selected.length === 1 ? "Termin übernehmen" : `${selected.length} Termine übernehmen`}
          </button>
        {/if}
        <button type="button" class="secondary" onclick={onclose}>{preview.cancelled ? "Schließen" : "Abbrechen"}</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .events {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--sp-2);
  }
  .events > li {
    display: flex;
    gap: var(--sp-2);
    align-items: flex-start;
    padding: var(--sp-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
  }
  .ev {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .ev span {
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .people {
    margin: var(--sp-1) 0 0;
    padding-left: var(--sp-4);
    font-size: var(--fs-s);
  }
  summary {
    cursor: pointer;
    font-size: var(--fs-s);
    color: var(--link);
  }
</style>
