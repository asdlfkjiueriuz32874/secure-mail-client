<script lang="ts" module>
  // Eigene, dünne, einfarbige Icons (Inline-SVG, 20×20-Raster, Strichstärke 1,5).
  // Keine Marken- oder Produktgrafiken; Farbe über currentColor.
  const PATHS: Record<string, string> = {
    inbox: "M3 11l2.2-6.2A1.5 1.5 0 0 1 6.6 4h6.8a1.5 1.5 0 0 1 1.4.8L17 11v4.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 15.5zM3 11h4l1 2h4l1-2h4",
    sent: "M17 3L8.5 11.5M17 3l-5 14-3.5-5.5L3 8z",
    draft: "M12 3H6a1.5 1.5 0 0 0-1.5 1.5v11A1.5 1.5 0 0 0 6 17h8a1.5 1.5 0 0 0 1.5-1.5V7zM12 3v4h3.5M7.5 11h5M7.5 14h3",
    trash: "M4 6h12M8 6V4.5h4V6M5.5 6l.8 10a1.5 1.5 0 0 0 1.5 1.4h4.4a1.5 1.5 0 0 0 1.5-1.4l.8-10M8.5 9v5.5M11.5 9v5.5",
    archive: "M4 4h12a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4.5 8v7.5A1.5 1.5 0 0 0 6 17h8a1.5 1.5 0 0 0 1.5-1.5V8M8 11h4",
    junk: "M10 3.5l6.5 3v4c0 3.5-2.8 5.8-6.5 6.5-3.7-.7-6.5-3-6.5-6.5v-4zM7.5 8.5l5 5M12.5 8.5l-5 5",
    folder: "M3 6.5A1.5 1.5 0 0 1 4.5 5h3.3l1.7 1.8h6A1.5 1.5 0 0 1 17 8.3v6.2a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z",
    outbox: "M10 13V3.5M6.5 7L10 3.5 13.5 7M3.5 12v3.5A1.5 1.5 0 0 0 5 17h10a1.5 1.5 0 0 0 1.5-1.5V12",
    flag: "M5 17V3.5M5 4h9l-2 3.5 2 3.5H5",
    reply: "M8 5L3.5 9.5 8 14M4 9.5h7a5 5 0 0 1 5 5V16",
    replyAll: "M7 5L2.5 9.5 7 14M11 5L6.5 9.5 11 14M7 9.5h5.5a5 5 0 0 1 5 5V16",
    forward: "M12 5l4.5 4.5L12 14M16 9.5H9a5 5 0 0 0-5 5V16",
    search: "M8.5 3.5a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM12.3 12.3L17 17",
    compose: "M10 4H5.5A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16h9a1.5 1.5 0 0 0 1.5-1.5V10M14.5 3.5l2 2L10 12l-2.6.6.6-2.6z",
    pane: "M5 4h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM11 4v12",
    chevronRight: "M7.5 5l5 5-5 5",
    chevronLeft: "M12.5 5l-5 5 5 5",
    bell: "M5.5 13.5V9a4.5 4.5 0 0 1 9 0v4.5l1.5 1.5H4zM8.5 17a1.5 1.5 0 0 0 3 0",
    pin: "M10 17.5s-5.5-5-5.5-9a5.5 5.5 0 0 1 11 0c0 4-5.5 9-5.5 9zM10 10.5a2 2 0 1 0 0-4 2 2 0 0 0 0 4z",
    phone: "M6.5 3h2l1 4-1.8 1.2a9 9 0 0 0 4.1 4.1L13 10.5l4 1v2A2.5 2.5 0 0 1 14.5 16C8.7 15.7 4.3 11.3 4 5.5A2.5 2.5 0 0 1 6.5 3z",
    note: "M5 3.5h10v13H5zM7.5 7h5M7.5 10h5M7.5 13h3",
    edit: "M12.5 4.5l3 3L8 15H5v-3zM11 6l3 3",
    chevronDown: "M5 7.5l5 5 5-5",
    chevronUp: "M5 12.5l5-5 5 5",
    unlock: "M6 9h8a1.5 1.5 0 0 1 1.5 1.5v5A1.5 1.5 0 0 1 14 17H6a1.5 1.5 0 0 1-1.5-1.5v-5A1.5 1.5 0 0 1 6 9zM7 9V6.5a3 3 0 0 1 5.8-1.1",
    lock: "M6 9h8a1.5 1.5 0 0 1 1.5 1.5v5A1.5 1.5 0 0 1 14 17H6a1.5 1.5 0 0 1-1.5-1.5v-5A1.5 1.5 0 0 1 6 9zM7 9V6.5a3 3 0 0 1 6 0V9",
    check: "M4.5 10.5l3.5 3.5 7.5-8",
    warning: "M10 3.5l7 12.5H3zM10 8.5v3.5M10 14.3v.2",
    sync: "M16 9a6 6 0 0 0-11-2.5M4 11a6 6 0 0 0 11 2.5M5 3.5v3h3M15 16.5v-3h-3",
    gear: "M15.98 8.35 L17.90 8.71 L17.90 11.29 L15.98 11.65 L15.39 13.06 L16.50 14.67 L14.67 16.50 L13.06 15.39 L11.65 15.98 L11.29 17.90 L8.71 17.90 L8.35 15.98 L6.94 15.39 L5.33 16.50 L3.50 14.67 L4.61 13.06 L4.02 11.65 L2.10 11.29 L2.10 8.71 L4.02 8.35 L4.61 6.94 L3.50 5.33 L5.33 3.50 L6.94 4.61 L8.35 4.02 L8.71 2.10 L11.29 2.10 L11.65 4.02 L13.06 4.61 L14.67 3.50 L16.50 5.33 L15.39 6.94ZM10 7.3a2.7 2.7 0 1 0 0 5.4 2.7 2.7 0 0 0 0-5.4z",
    // Tunnel: Bogen mit Pfeil hindurch.
    relay: "M3.5 15.5V10a6.5 6.5 0 0 1 13 0v5.5M2.5 15.5h15M6.5 12h7M11.5 10l2 2-2 2",
    rules: "M4 5h12M4 10h8M4 15h5M14 12.5l2 2 3-3.5",
    tag: "M3.5 3.5h6l7 7-6 6-7-7zM7 6.2a.8.8 0 1 0 0 1.6.8.8 0 0 0 0-1.6z",
    key: "M7 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7zM9.5 9.5L16 3M13.5 5.5l2 2",
    user: "M10 3.8a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4zM3.8 17a6.2 6.2 0 0 1 12.4 0",
    eye: "M2.5 10s2.8-5 7.5-5 7.5 5 7.5 5-2.8 5-7.5 5-7.5-5-7.5-5zM10 7.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4z",
    clip: "M14.5 9.5l-5 5a3 3 0 0 1-4.2-4.2l5.6-5.6a2 2 0 0 1 2.8 2.8l-5.4 5.4a1 1 0 0 1-1.4-1.4l4.8-4.8",
    plus: "M10 4.5v11M4.5 10h11",
    minus: "M4.5 10h11",
    star: "M10 3l2.1 4.4 4.8.6-3.5 3.3.9 4.8L10 13.8 5.7 16.1l.9-4.8L3.1 8l4.8-.6z",
    chevron: "M8 5.5l4.5 4.5L8 14.5",
    close: "M5.5 5.5l9 9M14.5 5.5l-9 9",
    calendar: "M5 5h10a1.5 1.5 0 0 1 1.5 1.5v8.5A1.5 1.5 0 0 1 15 16.5H5A1.5 1.5 0 0 1 3.5 15V6.5A1.5 1.5 0 0 1 5 5zM3.5 8.5h13M7 3.5v3M13 3.5v3",
    contacts: "M5 3.5h10a1.5 1.5 0 0 1 1.5 1.5v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 15V5A1.5 1.5 0 0 1 5 3.5zM10 6.5a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM6.8 14a3.3 3.3 0 0 1 6.4 0",
    bold: "M6 4h5a3 3 0 0 1 0 6H6zM6 10h6a3 3 0 0 1 0 6H6z",
    italic: "M9 4h6M5 16h6M12 4l-4 12",
    underline: "M6 3.5V9a4 4 0 0 0 8 0V3.5M5 16.5h10",
    heading: "M5 4v12M15 4v12M5 10h10",
    listBullet: "M8 5.5h8.5M8 10h8.5M8 14.5h8.5M4 5.5h.01M4 10h.01M4 14.5h.01",
    listOrdered: "M8.5 5.5H17M8.5 10H17M8.5 14.5H17M3.5 4.5l1-.5v3.5M3 13h2l-2 2.5h2",
    quote: "M5 5.5v9M8.5 7h8M8.5 10h8M8.5 13h5",
    link: "M8.5 11.5a3 3 0 0 0 4.2 0l2.8-2.8a3 3 0 0 0-4.2-4.2l-1 1M11.5 8.5a3 3 0 0 0-4.2 0l-2.8 2.8a3 3 0 0 0 4.2 4.2l1-1",
    undo: "M7 5.5L3.5 9 7 12.5M4 9h7.5a4.5 4.5 0 0 1 0 9H9",
    redo: "M13 5.5L16.5 9 13 12.5M16 9H8.5a4.5 4.5 0 0 0 0 9H11",
    userPlus: "M8.5 3.8a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4zM2.5 17a6 6 0 0 1 10.2-4.3M15.5 11.5v5M13 14h5",
    calendarPlus: "M5 5h10a1.5 1.5 0 0 1 1.5 1.5V10M10 16.5H5A1.5 1.5 0 0 1 3.5 15V6.5A1.5 1.5 0 0 1 5 5M3.5 8.5h13M7 3.5v3M13 3.5v3M15 12.5v5M12.5 15h5",
    unread: "M4.5 6h8M3.5 7v6.5A1.5 1.5 0 0 0 5 15h10.5A1.5 1.5 0 0 0 17 13.5V10M3.5 7l6.5 4.5 3-2.1M15.5 3.5a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
    mail: "M4.5 5h11A1.5 1.5 0 0 1 17 6.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 13.5v-7A1.5 1.5 0 0 1 4.5 5zM3.5 6l6.5 5 6.5-5",
    globe: "M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM3 10h14M4 6.5h12M4 13.5h12M10 3c-2.2 2-3 4.4-3 7s.8 5 3 7M10 3c2.2 2 3 4.4 3 7s-.8 5-3 7",
  };
  export type IconName = keyof typeof PATHS;
</script>

<script lang="ts">
  let { name, size = "m", label }: { name: string; size?: "s" | "m" | "l"; label?: string } = $props();
</script>

<svg
  class="icon {size}"
  viewBox="0 0 20 20"
  fill="none"
  stroke="currentColor"
  stroke-width="1.5"
  stroke-linecap="round"
  stroke-linejoin="round"
  role={label ? "img" : undefined}
  aria-label={label}
  aria-hidden={label ? undefined : "true"}
  focusable="false"
>
  <path d={PATHS[name] ?? ""} />
</svg>

<style>
  .icon {
    flex: none;
    display: inline-block;
    vertical-align: middle;
  }
  .s {
    width: var(--icon-s);
    height: var(--icon-s);
  }
  .m {
    width: var(--icon-m);
    height: var(--icon-m);
  }
  .l {
    width: var(--icon-l);
    height: var(--icon-l);
  }
</style>
