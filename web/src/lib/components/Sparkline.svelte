<script lang="ts">
  interface Props {
    rxHistory: number[];
    txHistory: number[];
  }
  let { rxHistory, txHistory }: Props = $props();

  const W = 164;
  const H = 32;

  function buildPoints(series: number[], maxVal: number): string {
    if (series.length < 2) return '';
    const step = W / (series.length - 1);
    return series
      .map((v, i) => {
        const x = (i * step).toFixed(1);
        const y = (H - 3 - (v / maxVal) * (H - 6)).toFixed(1);
        return `${x},${y}`;
      })
      .join(' ');
  }

  let peak = $derived(Math.max(1024, ...rxHistory, ...txHistory));
  let rxPoints = $derived(buildPoints(rxHistory, peak));
  let txPoints = $derived(buildPoints(txHistory, peak));
  let rxArea = $derived(rxPoints ? `0,${H} ${rxPoints} ${W},${H}` : '');
</script>

<svg viewBox="0 0 {W} {H}" class="h-8 w-[164px] shrink-0 overflow-visible" aria-hidden="true">
  <defs>
    <linearGradient id="jdeck-spark-fill" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="var(--rx-color)" stop-opacity="0.32" />
      <stop offset="100%" stop-color="var(--tx-color)" stop-opacity="0.04" />
    </linearGradient>
  </defs>
  {#if rxArea}
    <polygon points={rxArea} fill="url(#jdeck-spark-fill)" />
  {/if}
  {#if txPoints}
    <polyline
      points={txPoints}
      fill="none"
      stroke="var(--tx-color)"
      stroke-width="1.5"
      stroke-opacity="0.78"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
  {/if}
  {#if rxPoints}
    <polyline
      points={rxPoints}
      fill="none"
      stroke="var(--rx-color)"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
  {/if}
</svg>
