<script lang="ts">
  const paths = {
    studio: "M3 5h4m4 0h10M3 12h10m4 0h4M3 19h4m4 0h10M7 3v4h4V3zM13 10v4h4v-4zM7 17v4h4v-4z",
    apps: "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
    dynamics: "M2 12h4l3-9 5 18 3-9h5",
    close: "m6 6 12 12M18 6 6 18",
    search: "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 6 6",
    headphones: "M3 17v-5a9 9 0 0 1 18 0v5M3 14h5v7H5a2 2 0 0 1-2-2Zm18 0h-5v7h3a2 2 0 0 0 2-2Z",
    mic: "M9 5a3 3 0 1 1 6 0v6a3 3 0 1 1-6 0ZM5 10v1a7 7 0 0 0 14 0v-1m-7 8v4m-3 0h6",
    arrow: "M3 12h17m-6-6 6 6-6 6",
    record: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0Zm-6 0a4 4 0 1 1-8 0 4 4 0 1 1 8 0Z",
    play: "M6 3v18l14-9Z",
    pin: "M7 10V7a5 5 0 0 1 10 0v3M5 10h14v11H5ZM12 14v3",
    network: "M7 7a7 7 0 0 0 0 10M17 7a7 7 0 0 1 0 10M4 4a11 11 0 0 0 0 16M20 4a11 11 0 0 1 0 16M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z",
  };
  let { name, size = 16 }: { name: keyof typeof paths; size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor"
  stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
  <path d={paths[name]} />
</svg>
