<script lang="ts">
  // Einstellungen → Mitteilungen: neue E-Mails und Terminerinnerungen,
  // jeweils auch im gesperrten Zustand (nur Konto- bzw. Kalendername).
  import { onMount } from "svelte";
  import * as api from "./api";

  let prefs = $state<api.NotifyPrefs | null>(null);
  let error = $state("");

  onMount(async () => {
    try {
      prefs = await api.notifyPreferencesGet();
    } catch (e) {
      error = api.errorText(e);
    }
  });

  async function save(change: Partial<api.NotifyPrefs>) {
    if (!prefs) return;
    const next = { ...prefs, ...change };
    error = "";
    try {
      prefs = await api.notifyPreferencesSet(next);
    } catch (e) {
      error = api.errorText(e);
    }
  }
</script>

<div class="cards">
  {#if prefs}
    <section class="card" aria-labelledby="n-mail">
      <h3 id="n-mail">Neue E-Mails</h3>
      <label class="check">
        <input type="checkbox" checked={prefs.mail} onchange={(e) => save({ mail: e.currentTarget.checked })} data-testid="n-mail" />
        Mitteilung mit Absender und Betreff
      </label>
      <label class="check">
        <input type="checkbox" checked={prefs.mailLocked} onchange={(e) => save({ mailLocked: e.currentTarget.checked })} data-testid="n-mail-gesperrt" />
        Auch im gesperrten Zustand: „Neue E-Mail im Konto …“
      </label>
      <p class="hint">
        Neue Mails erkennt die App sofort (IMAP IDLE), bei Servern ohne IDLE spätestens nach einer Minute.
        Im gesperrten Zustand meldet sie sich dafür mit dem Passwort aus dem Schlüsselbund an, öffnet den
        Posteingang nur lesend und lädt nichts. Kontoname, Server und Benutzername liegen dafür außerhalb
        des Tresors in der App-Konfiguration.
      </p>
    </section>

    <section class="card" aria-labelledby="n-termine">
      <h3 id="n-termine">Terminerinnerungen</h3>
      <label class="check">
        <input type="checkbox" checked={prefs.reminders} onchange={(e) => save({ reminders: e.currentTarget.checked })} data-testid="n-termine" />
        Erinnerung mit Titel des Termins
      </label>
      <label class="check">
        <input
          type="checkbox"
          checked={prefs.remindersLocked}
          disabled={!prefs.reminders}
          onchange={(e) => save({ remindersLocked: e.currentTarget.checked })}
          data-testid="n-termine-gesperrt"
        />
        Auch im gesperrten Zustand: „Termin im Kalender … findet in x Minuten statt“
      </label>
      <p class="hint">
        Zeitpunkte und Kalendernamen der nächsten 7 Tage liegen dafür außerhalb des Tresors, ohne Titel,
        Ort oder Teilnehmer. Die Standard-Erinnerung stellst du unter „Kalender &amp; Kontakte“ ein.
      </p>
    </section>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .cards {
    padding: var(--sp-4) var(--sp-5) var(--sp-5);
    display: grid;
    gap: var(--sp-3);
    align-content: start;
  }
  .card {
    display: grid;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius-l);
    background: var(--bg-content);
  }
  h3 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-m);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-weight: 400;
  }
  .check input {
    margin: 0;
    accent-color: var(--accent);
  }
  .hint {
    margin: 0;
  }
</style>
