<script module lang="ts">
  // Je Version nur einmal pro Programmlauf hinweisen (auch über Sperren).
  const shown = new Set<string>();
</script>

<script lang="ts">
  // Dezenter Hinweis im entsperrten Fenster (Feature 28), sobald ein Update
  // geladen ist. Ohne Darstellung; nutzt die Meldungen unten rechts.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { showToast } from "./toast.svelte";
  import { updateNotice } from "./update";

  function notice(s: api.UpdateState) {
    const text = updateNotice(s);
    if (!text || !("version" in s)) return;
    const key = `${s.state}:${s.version}`;
    if (shown.has(key)) return;
    shown.add(key);
    showToast(text, 10_000);
  }

  onMount(() => {
    api.updateStatus().then(
      (i) => notice(i.status),
      () => {},
    );
    const off = api.onUpdate(notice).catch(() => null);
    return () => {
      void off.then((f) => f?.());
    };
  });
</script>
