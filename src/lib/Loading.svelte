<script lang="ts">
  // #197: Ladeanzeige (Symbol und Text). Erscheint erst nach kurzer
  // Verzögerung, damit schnelles Laden nicht flackert; bei reduzierter
  // Bewegung dreht sich das Symbol nicht.
  import Icon from "./Icon.svelte";

  let { text, testid = "laden" }: { text: string; testid?: string } = $props();
</script>

<p class="loading" role="status" data-testid={testid}>
  <span class="icon" aria-hidden="true"><Icon name="spinner" size="m" /></span>
  <span>{text}</span>
</p>

<style>
  .loading {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    padding: var(--sp-6) var(--sp-4);
    color: var(--text-2);
    font-size: var(--fs-s);
    text-align: center;
    opacity: 0;
    animation: erscheinen 0s linear 200ms forwards;
  }
  .icon {
    display: inline-flex;
    color: var(--accent);
  }
  @media (prefers-reduced-motion: no-preference) {
    .icon :global(svg) {
      animation: drehen 0.9s linear infinite;
    }
  }
  @keyframes drehen {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes erscheinen {
    to {
      opacity: 1;
    }
  }
</style>
