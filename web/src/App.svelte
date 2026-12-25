<script lang="ts">
  import {
    Activity,
    ArrowDown,
    ArrowUp,
    Check,
    ChevronDown,
    ChevronUp,
    Copy,
    Cpu,
    ExternalLink,
    Globe,
    LifeBuoy,
    Moon,
    Pin,
    Plus,
    Power,
    Radio,
    RefreshCw,
    RotateCcw,
    Search,
    ShieldAlert,
    Sun,
    Terminal,
    Trash2,
    Wifi,
    X,
    Zap,
  } from '@lucide/svelte';
  import { cubicOut } from 'svelte/easing';
  import { fade, fly } from 'svelte/transition';
  import {
    api,
    formatBytes,
    formatRate,
    formatUptime,
    subscribeEvents,
    type AppSnapshot,
    type LogEntry,
  } from './lib/api';
  import Sparkline from './lib/components/Sparkline.svelte';

  function initialTheme(): 'dark' | 'light' {
    if (typeof document !== 'undefined') {
      return document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';
    }
    return 'dark';
  }

  let theme = $state<'dark' | 'light'>(initialTheme());

  function toggleTheme() {
    theme = theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem('jumble-deck-theme', theme);
    } catch {}
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) {
      meta.setAttribute('content', theme === 'light' ? '#d8e2f3' : '#0c1122');
    }
  }

  let snap = $state<AppSnapshot | null>(null);
  let logs = $state<LogEntry[]>([]);
  let rxHistory = $state<number[]>(new Array(24).fill(0));
  let txHistory = $state<number[]>(new Array(24).fill(0));
  let nowSec = $state(Math.floor(Date.now() / 1000));

  let toast = $state<{ kind: 'error' | 'ok'; text: string } | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let busyProfileId = $state<string | null>(null);
  let pingingIds = $state<Record<string, boolean>>({});
  let refreshingSubId = $state<string | null>(null);

  // Filters & UI state (defaults to the top/first subscription on load)
  let selectedSubFilter = $state<string | null>(null);
  let searchQuery = $state('');
  let showAddForm = $state(false);
  let addInput = $state('');
  let addName = $state('');
  let addUserAgent = $state('');
  let addingSub = $state(false);

  let logsOpen = $state(false);
  let logFilter = $state<'all' | 'info' | 'warn' | 'error'>('all');
  let copiedCapCmd = $state(false);

  function notify(kind: 'error' | 'ok', text: string) {
    if (toastTimer) clearTimeout(toastTimer);
    toast = { kind, text };
    toastTimer = setTimeout(() => {
      toast = null;
      toastTimer = null;
    }, 4000);
  }

  function dismissToast() {
    if (toastTimer) {
      clearTimeout(toastTimer);
      toastTimer = null;
    }
    toast = null;
  }

  function syncSubFilter(s: AppSnapshot) {
    if (selectedSubFilter === null) {
      selectedSubFilter = s.subscriptions[0]?.id ?? 'all';
    } else if (
      selectedSubFilter !== 'all' &&
      !s.subscriptions.some((sub) => sub.id === selectedSubFilter)
    ) {
      selectedSubFilter = s.subscriptions[0]?.id ?? 'all';
    }
  }

  $effect(() => {
    let alive = true;
    api
      .getState()
      .then((s) => {
        if (alive) {
          snap = s;
          syncSubFilter(s);
        }
      })
      .catch((e) => notify('error', `Backend unreachable: ${e.message}`));

    api
      .getLogs()
      .then((l) => {
        if (alive) logs = l;
      })
      .catch(() => {});

    const unsub = subscribeEvents((msg) => {
      if (msg.event === 'state') {
        snap = msg.data;
        syncSubFilter(msg.data);
      } else if (msg.event === 'log') {
        logs = [...logs.slice(-499), msg.data];
      } else if (msg.event === 'traffic') {
        if (snap) snap.traffic = msg.data;
        rxHistory = [...rxHistory.slice(1), msg.data.rx_bps];
        txHistory = [...txHistory.slice(1), msg.data.tx_bps];
      } else if (msg.event === 'latency') {
        if (snap) {
          snap.latencies = { ...snap.latencies, [msg.data.profile_id]: msg.data.ms };
        }
        const next = { ...pingingIds };
        delete next[msg.data.profile_id];
        pingingIds = next;
      }
    });

    const timer = setInterval(() => {
      nowSec = Math.floor(Date.now() / 1000);
    }, 1000);

    return () => {
      alive = false;
      unsub();
      clearInterval(timer);
    };
  });

  let activeProfile = $derived(
    snap?.profiles.find((p) => p.id === snap?.active_profile_id) ?? null,
  );

  let subscriptionCards = $derived.by(() => {
    if (!snap) return [];
    return snap.subscriptions.map((sub) => {
      const count = snap!.profiles.filter((p) => p.subscription_id === sub.id).length;
      const used = sub.user_info ? sub.user_info.upload + sub.user_info.download : 0;
      const pct =
        sub.user_info && sub.user_info.total > 0
          ? Math.min(100, (used / sub.user_info.total) * 100)
          : 0;
      return { sub, count, used, pct };
    });
  });

  let filteredProfiles = $derived.by(() => {
    if (!snap) return [];
    const activeFilter = selectedSubFilter ?? snap.subscriptions[0]?.id ?? 'all';
    const q = searchQuery.trim().toLowerCase();
    return snap.profiles
      .filter((p) => {
        if (activeFilter !== 'all' && p.subscription_id !== activeFilter) return false;
        if (!q) return true;
        return (
          p.name.toLowerCase().includes(q) ||
          p.address.toLowerCase().includes(q) ||
          p.protocol.toLowerCase().includes(q)
        );
      })
      .map((p) => ({
        p,
        active: snap!.active_profile_id === p.id && isConnected,
        loading: busyProfileId === p.id,
        ms: snap!.latencies[p.id],
        badge: templateBadge(p.template_kind),
      }));
  });

  let filteredLogs = $derived(
    logFilter === 'all' ? logs : logs.filter((l) => l.level === logFilter),
  );

  let isConnected = $derived(snap?.status === 'connected');
  let isBusy = $derived(
    snap?.status === 'connecting' || snap?.status === 'reconnecting',
  );

  let systemIssues = $derived.by(() => {
    if (!snap) return [] as string[];
    const issues: string[] = [];
    if (!snap.health.xray_found) issues.push('Ядро Xray не найдено в системе');
    if (snap.settings.tun_enabled && !snap.health.xray_has_tun_caps) {
      issues.push('Нет системных прав для TUN (после обновления Xray)');
    }
    if (snap.settings.tun_enabled && !snap.health.dns_ok) {
      issues.push(
        snap.health.dns_mode === 'no DNS'
          ? 'В /etc/resolv.conf не указан DNS-сервер'
          : 'DNS работает через локальный роутер',
      );
    }
    if (!snap.health.geosite_found) issues.push('Отсутствует база правил geosite.dat');
    if (snap.status === 'error') {
      issues.push(snap.status_message || 'Ошибка запуска подключения');
    }
    return issues;
  });

  async function togglePower() {
    if (!snap) return;
    try {
      if (isConnected || isBusy) {
        snap = await api.disconnect();
      } else {
        const target = snap.active_profile_id ?? snap.profiles[0]?.id;
        if (!target) {
          notify('error', 'Добавь подписку или ссылку сервера');
          return;
        }
        busyProfileId = target;
        snap = await api.connect(target);
      }
    } catch (e) {
      notify('error', (e as Error).message);
    } finally {
      busyProfileId = null;
    }
  }

  async function handleConnect(id: string) {
    if (isBusy || busyProfileId) return;
    busyProfileId = id;
    try {
      snap = await api.connect(id);
    } catch (e) {
      notify('error', (e as Error).message);
    } finally {
      busyProfileId = null;
    }
  }

  async function handleReconnect() {
    try {
      snap = await api.reconnect();
    } catch (e) {
      notify('error', (e as Error).message);
    }
  }

  async function handleAddSubscription(ev: SubmitEvent) {
    ev.preventDefault();
    if (!addInput.trim()) return;
    addingSub = true;
    try {
      const created = await api.addSubscription({
        input: addInput.trim(),
        name: addName.trim() || null,
        send_hwid: true,
        user_agent: addUserAgent.trim() || null,
      });
      addInput = '';
      addName = '';
      showAddForm = false;
      notify('ok', `Подписка «${created.name}» добавлена (${created.format})`);
    } catch (e) {
      notify('error', (e as Error).message);
    } finally {
      addingSub = false;
    }
  }

  async function handleRefreshSub(id: string) {
    refreshingSubId = id;
    try {
      const res = await api.refreshSubscription(id);
      notify('ok', `Обновлено профилей: ${res.imported}`);
    } catch (e) {
      notify('error', (e as Error).message);
    } finally {
      refreshingSubId = null;
    }
  }

  async function handleDeleteSub(id: string) {
    try {
      await api.deleteSubscription(id);
      if (selectedSubFilter === id) selectedSubFilter = null;
      notify('ok', 'Подписка удалена');
    } catch (e) {
      notify('error', (e as Error).message);
    }
  }

  async function handlePing(id: string, ev: MouseEvent) {
    ev.stopPropagation();
    pingingIds = { ...pingingIds, [id]: true };
    try {
      await api.pingProfile(id);
    } finally {
      const next = { ...pingingIds };
      delete next[id];
      pingingIds = next;
    }
  }

  async function handlePingAll() {
    if (!snap) return;
    const mark: Record<string, boolean> = {};
    for (const p of snap.profiles) mark[p.id] = true;
    pingingIds = mark;
    try {
      await api.pingAll();
    } catch (e) {
      notify('error', (e as Error).message);
      pingingIds = {};
    }
  }

  async function setRoutingMode(mode: 'bypass_ru' | 'global') {
    try {
      snap = await api.updateSettings({
        routing_mode: mode,
        tun_enabled: null,
        auto_connect: null,
        socks_port: null,
        http_port: null,
      });
    } catch (e) {
      notify('error', (e as Error).message);
    }
  }

  async function setTunEnabled(enabled: boolean) {
    if (!snap || snap.settings.tun_enabled === enabled) return;
    try {
      snap = await api.updateSettings({
        routing_mode: null,
        tun_enabled: enabled,
        auto_connect: null,
        socks_port: null,
        http_port: null,
      });
    } catch (e) {
      notify('error', (e as Error).message);
    }
  }

  async function setAutoConnect(enabled: boolean) {
    if (!snap || snap.settings.auto_connect === enabled) return;
    try {
      snap = await api.updateSettings({
        routing_mode: null,
        tun_enabled: null,
        auto_connect: enabled,
        socks_port: null,
        http_port: null,
      });
    } catch (e) {
      notify('error', (e as Error).message);
    }
  }

  async function copyCapCmd(text: string) {
    await navigator.clipboard.writeText(text);
    copiedCapCmd = true;
    setTimeout(() => (copiedCapCmd = false), 1400);
  }

  function templateBadge(kind: string): { label: string; cls: string } {
    switch (kind) {
      case 'xray_json':
      case 'xray_cascade':
      case 'xray_auto':
        return { label: 'XRAY JSON', cls: 'tpl-json' };
      case 'share_link':
        return { label: 'SHARE LINK', cls: 'tpl-share' };
      default:
        return { label: kind.toUpperCase(), cls: 'tpl-auto' };
    }
  }

  function latencyColorVar(ms: number | null | undefined): string {
    if (ms === undefined) return 'var(--text-3)';
    if (ms === null) return 'var(--err-color)';
    if (ms < 120) return 'var(--ok-color)';
    if (ms < 280) return 'var(--warn-color)';
    return 'var(--err-color)';
  }

  function isHttpUrl(raw: string | null | undefined): raw is string {
    return typeof raw === 'string' && (raw.startsWith('https://') || raw.startsWith('http://'));
  }

  function formatLogTime(ts: number): string {
    const d = new Date(ts * 1000);
    return d.toTimeString().slice(0, 8);
  }
</script>

<div class="mx-auto flex min-h-screen max-w-[1440px] flex-col gap-[18px] p-4 lg:p-6">
  <!-- TOP COMMAND DECK -->
  <header class="deck-card reveal flex flex-wrap items-center justify-between gap-4 px-5 py-3">
    <div class="flex items-center gap-3.5">
      <img
        src="/icon-192.png"
        alt="JumbleDeck"
        class="h-[42px] w-[42px] shrink-0 select-none drop-shadow-[0_4px_12px_rgba(68,128,255,0.34)]"
      />

      <div>
        <div class="flex items-center gap-2 font-mono text-[11px] tracking-[0.14em] uppercase">
          <span class="brand-label font-bold">JumbleDeck</span>
          <span style="color: var(--text-3);">·</span>
          <span
            class="inline-flex items-center gap-1.5 font-semibold"
            style="color: {isConnected
              ? 'var(--ok-color)'
              : snap?.status === 'error'
                ? 'var(--err-color)'
                : isBusy
                  ? 'var(--warn-color)'
                  : 'var(--text-3)'};"
          >
            <span
              class="h-[7px] w-[7px] rounded-full {isBusy ? 'animate-pulse' : ''}"
              style="background: {isConnected
                ? 'var(--ok-color)'
                : snap?.status === 'error'
                  ? 'var(--err-color)'
                  : isBusy
                    ? 'var(--warn-color)'
                    : 'var(--text-3)'}; {isConnected ? 'box-shadow: var(--ok-glow);' : ''}"
            ></span>
            {snap?.status ?? 'offline'}
          </span>
        </div>

        <div class="mt-0.5 flex flex-wrap items-center gap-2">
          <h1 class="text-lg font-bold tracking-tight" style="color: var(--text);">
            {#if activeProfile}
              {activeProfile.name}
            {:else if snap?.status_message}
              {snap.status_message}
            {:else}
              Туннель отключён. Выбери сервер
            {/if}
          </h1>
        </div>
      </div>
    </div>

    <!-- CONTROLS + TELEMETRY + POWER -->
    <div class="flex flex-wrap items-center gap-2.5">
      <!-- Routing Mode Toggle -->
      <div
        class="inline-flex rounded-[12px] p-[3px] font-mono text-xs"
        style="background: var(--surface-2); border: 1px solid var(--border-inner);"
      >
        <button
          onclick={() => setRoutingMode('bypass_ru')}
          title="Правила подписки: РФ и локальная сеть напрямую, остальное через туннель"
          class="rounded-[9px] px-3 py-1.5 transition {snap?.settings.routing_mode === 'bypass_ru'
            ? 'brand-btn font-semibold'
            : ''}"
          style={snap?.settings.routing_mode === 'bypass_ru' ? '' : 'color: var(--text-2);'}
        >
          Smart
        </button>
        <button
          onclick={() => setRoutingMode('global')}
          title="Весь трафик через туннель без правил маршрутизации"
          class="rounded-[9px] px-3 py-1.5 transition {snap?.settings.routing_mode === 'global'
            ? 'global-btn font-semibold'
            : ''}"
          style={snap?.settings.routing_mode === 'global' ? '' : 'color: var(--text-2);'}
        >
          Global
        </button>
      </div>

      <!-- Theme toggle -->
      <button
        onclick={toggleTheme}
        class="deck-tool-btn rounded-[12px] p-2"
        title={theme === 'dark' ? 'Переключить на светлую тему' : 'Переключить на тёмную тему'}
        aria-label={theme === 'dark' ? 'Светлая тема' : 'Тёмная тема'}
      >
        {#if theme === 'dark'}
          <Sun class="h-4 w-4" />
        {:else}
          <Moon class="h-4 w-4" />
        {/if}
      </button>

      <!-- Live traffic + Sparkline -->
      <div class="deck-well hidden items-center gap-3.5 px-3.5 py-2 sm:flex">
        <Sparkline {rxHistory} {txHistory} />
        <div class="flex w-[94px] shrink-0 flex-col gap-0.5 font-mono text-[11px] font-semibold tabular-nums">
          <span class="inline-flex items-center gap-1 whitespace-nowrap" style="color: var(--rx-color);">
            <ArrowDown class="h-3 w-3 shrink-0" />
            {formatRate(snap?.traffic.rx_bps ?? 0)}
          </span>
          <span class="inline-flex items-center gap-1 whitespace-nowrap" style="color: var(--tx-color);">
            <ArrowUp class="h-3 w-3 shrink-0" />
            {formatRate(snap?.traffic.tx_bps ?? 0)}
          </span>
        </div>
        <div
          class="w-[80px] shrink-0 pl-3 font-mono text-[11px] tabular-nums"
          style="border-left: 1px solid var(--border-inner); color: var(--text-2);"
        >
          <div class="font-medium whitespace-nowrap">
            {formatUptime(snap?.connected_since ?? null, nowSec)}
          </div>
          <div class="whitespace-nowrap text-[10px]" style="color: var(--text-3);">
            {formatBytes((snap?.traffic.rx_total ?? 0) + (snap?.traffic.tx_total ?? 0))}
          </div>
        </div>
      </div>

      <!-- Large Power Switch on far right -->
      <button
        onclick={togglePower}
        disabled={isBusy}
        class="group relative ml-1.5 flex h-[58px] w-[58px] shrink-0 items-center justify-center rounded-[16px] transition-all {isConnected
          ? 'signal-pulse brand-btn border-transparent'
          : isBusy
            ? 'border'
            : 'deck-tool-btn'}"
        style={isBusy
          ? 'border-color: var(--warn-border); background: var(--warn-bg); color: var(--warn-color);'
          : ''}
        title={isConnected ? 'Отключить туннель' : 'Подключить туннель'}
      >
        <Power class="h-6 w-6 transition-transform group-active:scale-90" />
      </button>
    </div>
  </header>

  <!-- MAIN TWO-COLUMN DECK -->
  <div class="grid flex-1 grid-cols-1 items-start gap-[18px] lg:grid-cols-[420px_1fr]">
    <!-- LEFT RAIL: SUBSCRIPTIONS + SYSTEM HEALTH -->
    <aside class="flex flex-col gap-[18px]">
      <section class="deck-card reveal p-[18px]">
        <div class="mb-3.5 flex items-center justify-between">
          <div class="flex items-center gap-2">
            <Radio class="h-4 w-4" style="color: var(--accent-text);" />
            <h2
              class="font-mono text-[11.5px] font-bold tracking-[0.1em] uppercase"
              style="color: var(--text-2);"
            >
              Подписки ({snap?.subscriptions.length ?? 0})
            </h2>
          </div>
          <button
            onclick={() => (showAddForm = true)}
            class="brand-btn inline-flex items-center gap-1 rounded-[10px] px-3 py-1.5 font-mono text-[11.5px] font-semibold transition"
          >
            <Plus class="h-3.5 w-3.5" />
            Добавить
          </button>
        </div>

        <div class="flex flex-col gap-2.5">
          {#if !snap || snap.subscriptions.length === 0}
            <div
              class="rounded-xl border border-dashed p-4 text-center text-xs"
              style="border-color: var(--border); color: var(--text-3);"
            >
              Подписок пока нет. Нажми «Добавить» и вставь ссылку Remnawave.
            </div>
          {:else}
            {#each subscriptionCards as { sub, count, used, pct } (sub.id)}
              <div
                onclick={(e) => {
                  if ((e.target as HTMLElement | null)?.closest('a, button')) return;
                  selectedSubFilter = sub.id;
                }}
                onkeydown={(e) => {
                  if ((e.key === 'Enter' || e.key === ' ') && e.target === e.currentTarget) {
                    e.preventDefault();
                    selectedSubFilter = sub.id;
                  }
                }}
                role="button"
                tabindex="0"
                class="deck-sub-card cursor-pointer p-3.5 {selectedSubFilter === sub.id ? 'is-selected' : ''}"
              >
                <div class="flex items-start justify-between gap-2">
                  <div class="min-w-0 flex-1 text-left">
                    <div class="flex items-center gap-1.5">
                      {#if sub.pinned}
                        <Pin class="h-3 w-3 shrink-0" style="color: var(--accent-violet);" />
                      {/if}
                      <span class="truncate text-[14.5px] font-semibold" style="color: var(--text);">
                        {sub.name}
                      </span>
                    </div>
                    <div
                      class="mt-1 flex flex-wrap items-center gap-1.5 font-mono text-[10.5px]"
                      style="color: var(--text-3);"
                    >
                      <span
                        class="rounded px-1.5 py-0.5 font-semibold uppercase"
                        style="background: var(--chip-bg); color: var(--text-2);"
                      >
                        {sub.format}
                      </span>
                      <span>{count} серв.</span>
                      {#if sub.update_interval_hours}
                        <span>· ↻{sub.update_interval_hours}h</span>
                      {/if}
                    </div>
                  </div>

                  {#if sub.has_url}
                    <button
                      onclick={() => handleRefreshSub(sub.id)}
                      disabled={refreshingSubId === sub.id}
                      class="deck-tool-btn inline-flex shrink-0 items-center gap-1.5 rounded-[9px] px-2.5 py-1 font-mono text-[11px] disabled:opacity-50"
                      title="Обновить список серверов из подписки"
                    >
                      <RefreshCw
                        class="h-3 w-3 {refreshingSubId === sub.id ? 'animate-spin' : ''}"
                        style={refreshingSubId === sub.id ? 'color: var(--accent-text);' : ''}
                      />
                      Обновить
                    </button>
                  {/if}
                </div>

                {#if sub.user_info}
                  <div class="mt-3">
                    <div
                      class="mb-1.5 flex justify-between font-mono text-[10.5px] font-medium"
                      style="color: var(--text-2);"
                    >
                      <span>
                        {formatBytes(used)} / {sub.user_info.total > 0
                          ? formatBytes(sub.user_info.total)
                          : '∞'}
                      </span>
                      <span>
                        {#if sub.user_info.expire}
                          до {new Date(sub.user_info.expire * 1000).toLocaleDateString('ru-RU')}
                        {:else}
                          без срока
                        {/if}
                      </span>
                    </div>
                    {#if sub.user_info.total > 0}
                      <div
                        class="h-1.5 overflow-hidden rounded-full"
                        style="background: var(--chip-bg);"
                      >
                        <div
                          class="h-full rounded-full"
                          style="width: {pct.toFixed(1)}%; background: var(--brand-grad);"
                        ></div>
                      </div>
                    {/if}
                  </div>
                {/if}

                {#if sub.sub_info}
                  <div
                    class="mt-2.5 rounded-[9px] border px-2.5 py-1.5 text-[11px]"
                    style={sub.sub_info.color === 'red'
                      ? 'border-color: var(--toast-err-border); background: var(--toast-err-bg); color: var(--toast-err-text);'
                      : sub.sub_info.color === 'green'
                        ? 'border-color: var(--toast-ok-border); background: var(--toast-ok-bg); color: var(--toast-ok-text);'
                        : 'border-color: var(--badge-auto-border); background: var(--badge-auto-bg); color: var(--accent-text);'}
                  >
                    <p class="leading-snug">{sub.sub_info.text}</p>
                    {#if sub.sub_info.button_text && isHttpUrl(sub.sub_info.button_link)}
                      <a
                        href={sub.sub_info.button_link}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="mt-1 inline-flex items-center gap-1 font-mono text-[10px] underline underline-offset-2"
                      >
                        {sub.sub_info.button_text}
                        <ExternalLink class="h-2.5 w-2.5" />
                      </a>
                    {/if}
                  </div>
                {/if}

                {#if sub.announce}
                  <div class="deck-announce mt-2.5 rounded-[10px] px-3 py-2 text-[11px] leading-snug">
                    <p class="whitespace-pre-line">{sub.announce}</p>
                    {#if isHttpUrl(sub.announce_url)}
                      <a
                        href={sub.announce_url}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="mt-1 inline-flex items-center gap-1 font-mono text-[10px] font-medium hover:underline"
                        style="color: var(--accent-text);"
                      >
                        Открыть ссылку
                        <ExternalLink class="h-2.5 w-2.5" />
                      </a>
                    {/if}
                  </div>
                {/if}

                <div
                  class="mt-2.5 flex items-center justify-between gap-2 pt-2 font-mono text-[10.5px]"
                  style="border-top: 1px solid var(--border-inner);"
                >
                  <div class="flex flex-wrap items-center gap-3">
                    {#if isHttpUrl(sub.support_url)}
                      <a
                        href={sub.support_url}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="inline-flex items-center gap-1 font-medium transition hover:underline"
                        style="color: var(--text-2);"
                      >
                        <LifeBuoy class="h-3 w-3" />
                        Поддержка
                      </a>
                    {/if}
                    {#if isHttpUrl(sub.web_page_url)}
                      <a
                        href={sub.web_page_url}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="inline-flex items-center gap-1 font-medium transition hover:underline"
                        style="color: var(--text-2);"
                      >
                        <ExternalLink class="h-3 w-3" />
                        Кабинет
                      </a>
                    {/if}
                  </div>
                  <button
                    onclick={() => handleDeleteSub(sub.id)}
                    class="ml-auto rounded-md p-1 transition hover:bg-rose-500/15 hover:text-rose-400"
                    style="color: var(--text-3);"
                    title="Удалить подписку"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            {/each}
          {/if}
        </div>
      </section>

      <!-- SYSTEM HEALTH / SUPPORT CARD -->
      <section class="deck-card reveal p-[18px] text-xs">
        <div class="mb-3.5 flex items-center justify-between gap-2">
          <div class="flex items-center gap-2">
            <Cpu class="h-4 w-4" style="color: var(--accent-violet);" />
            <h2
              class="font-mono text-[11.5px] font-bold tracking-[0.1em] uppercase"
              style="color: var(--text-2);"
            >
              Система
            </h2>
          </div>

          <div class="flex items-center gap-2">
            {#if snap?.health.xray_version}
              <span class="truncate font-mono text-[11px]" style="color: var(--text-3);">
                {snap.health.xray_version.split(' ').slice(0, 2).join(' ')}
              </span>
            {/if}
            {#if isConnected}
              <button
                onclick={handleReconnect}
                class="deck-tool-btn rounded-[10px] p-1.5"
                title="Переподключить Xray"
                aria-label="Переподключить Xray"
              >
                <RotateCcw class="h-3.5 w-3.5" />
              </button>
            {/if}
          </div>
        </div>

        <div class="space-y-3 text-[12.5px]">
          <div class="flex items-center justify-between">
            <span style="color: var(--text-3);">Состояние</span>
            {#if systemIssues.length === 0}
              <span class="font-mono text-[12px] font-semibold" style="color: var(--ok-color);">
                Всё в порядке ✓
              </span>
            {:else}
              <span
                class="inline-flex items-center gap-1 font-mono text-[12px] font-semibold"
                style="color: var(--warn-color);"
              >
                <ShieldAlert class="h-3.5 w-3.5" />
                Есть неполадки
              </span>
            {/if}
          </div>

          <div class="flex items-center justify-between gap-2">
            <span class="font-medium" style="color: var(--text-2);">Режим сети</span>
            <div
              class="inline-flex rounded-[10px] p-[2.5px] font-mono text-[11px]"
              style="background: var(--surface-2); border: 1px solid var(--border-inner);"
              role="group"
              aria-label="Режим сети"
            >
              <button
                onclick={() => setTunEnabled(true)}
                title="Системный TUN (jdeck0): весь трафик системы"
                class="rounded-[7.5px] px-2.5 py-1 transition {snap?.settings.tun_enabled
                  ? 'brand-btn font-semibold'
                  : 'opacity-70 hover:opacity-100'}"
                style={snap?.settings.tun_enabled ? '' : 'color: var(--text-3);'}
              >
                TUN
              </button>
              <button
                onclick={() => setTunEnabled(false)}
                title="Локальный SOCKS5/HTTP прокси (:10808)"
                class="rounded-[7.5px] px-2.5 py-1 transition {snap && !snap.settings.tun_enabled
                  ? 'font-semibold'
                  : 'opacity-65 hover:opacity-100'}"
                style={snap && !snap.settings.tun_enabled
                  ? 'background: var(--chip-bg); color: var(--text-2);'
                  : 'color: var(--text-3);'}
              >
                SOCKS
              </button>
            </div>
          </div>

          <div class="flex items-center justify-between gap-2">
            <span class="font-medium" style="color: var(--text-2);">Автоподключение</span>
            <div
              class="inline-flex rounded-[10px] p-[2.5px] font-mono text-[11px]"
              style="background: var(--surface-2); border: 1px solid var(--border-inner);"
              role="group"
              aria-label="Автоподключение"
            >
              <button
                onclick={() => setAutoConnect(true)}
                title="Подключаться автоматически при запуске системы"
                class="rounded-[7.5px] px-2.5 py-1 transition {snap?.settings.auto_connect
                  ? 'brand-btn font-semibold'
                  : 'opacity-70 hover:opacity-100'}"
                style={snap?.settings.auto_connect ? '' : 'color: var(--text-3);'}
              >
                Вкл
              </button>
              <button
                onclick={() => setAutoConnect(false)}
                title="Подключаться только вручную"
                class="rounded-[7.5px] px-2.5 py-1 transition {snap && !snap.settings.auto_connect
                  ? 'font-semibold'
                  : 'opacity-65 hover:opacity-100'}"
                style={snap && !snap.settings.auto_connect
                  ? 'background: var(--chip-bg); color: var(--text-2);'
                  : 'color: var(--text-3);'}
              >
                Выкл
              </button>
            </div>
          </div>
        </div>

        {#if systemIssues.length > 0}
          <div
            class="mt-3 rounded-[10px] border p-2.5 text-[11px]"
            style="border-color: var(--warn-border); background: var(--warn-bg); color: var(--warn-text);"
          >
            <ul class="space-y-1">
              {#each systemIssues as issue}
                <li>• {issue}</li>
              {/each}
            </ul>
            <p class="mt-2 font-sans text-[11px] opacity-90">
              Если подключение не работает, напишите в поддержку и приложите скриншот этого блока.
            </p>
            {#if snap && snap.settings.tun_enabled && !snap.health.xray_has_tun_caps}
              <button
                onclick={() =>
                  copyCapCmd(
                    `pkexec setcap cap_net_admin,cap_net_raw+ep ${snap?.settings.xray_path ?? '/usr/bin/xray'}`,
                  )}
                class="deck-tool-btn mt-2 flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left text-[10.5px]"
              >
                <span class="truncate">pkexec setcap cap_net_admin,cap_net_raw+ep {snap?.settings.xray_path ?? '/usr/bin/xray'}</span>
                {#if copiedCapCmd}
                  <Check class="h-3 w-3 shrink-0" style="color: var(--ok-color);" />
                {:else}
                  <Copy class="h-3 w-3 shrink-0" />
                {/if}
              </button>
            {/if}
          </div>
        {/if}
      </section>
    </aside>

    <!-- RIGHT MAIN CANVAS: PROFILES + LIVE LOGS -->
    <main class="flex min-w-0 flex-col gap-[18px]">
      <section class="deck-card reveal flex flex-col p-[18px]">
        <!-- Toolbar -->
        <div class="mb-4 flex flex-wrap items-center justify-between gap-2.5">
          <div class="relative min-w-[220px] flex-1">
            <Search
              class="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2"
              style="color: var(--text-3);"
            />
            <input
              bind:value={searchQuery}
              placeholder="Поиск сервера или протокола…"
              class="deck-input w-full rounded-[12px] py-2 pr-3 pl-9 text-xs"
            />
          </div>

          <div class="flex items-center gap-2">
            {#if selectedSubFilter !== 'all'}
              <button
                onclick={() => (selectedSubFilter = 'all')}
                class="deck-tool-btn is-accent rounded-[12px] px-3 py-2 font-mono text-xs"
              >
                Показать все ({snap?.profiles.length ?? 0})
              </button>
            {/if}
            <button
              onclick={handlePingAll}
              class="deck-tool-btn inline-flex items-center gap-1.5 rounded-[12px] px-3 py-2 font-mono text-xs"
            >
              <Zap class="h-3.5 w-3.5" style="color: var(--accent-violet);" />
              Ping All
            </button>
          </div>
        </div>

        <!-- Profiles Grid -->
        {#if filteredProfiles.length === 0}
          <div
            class="flex flex-1 flex-col items-center justify-center rounded-xl border border-dashed py-16 text-center"
            style="border-color: var(--border);"
          >
            <Globe class="mb-3 h-8 w-8" style="color: var(--text-3);" />
            <p class="text-sm font-medium" style="color: var(--text-2);">
              Нет серверов для отображения
            </p>
            <p class="mt-1 text-xs" style="color: var(--text-3);">
              Добавь Remnawave-подписку слева или сбрось фильтр поиска
            </p>
          </div>
        {:else}
          <div class="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
            {#each filteredProfiles as { p, active, loading, ms, badge } (p.id)}
              <div
                onclick={() => handleConnect(p.id)}
                onkeydown={(e) => e.key === 'Enter' && handleConnect(p.id)}
                role="button"
                tabindex="0"
                class="deck-server-card group relative flex cursor-pointer flex-col justify-between overflow-hidden p-4 {active
                  ? 'is-active'
                  : ''}"
              >
                <div class="flex items-start justify-between gap-2">
                  <div class="min-w-0">
                    <div class="truncate text-sm font-semibold" style="color: var(--text);">
                      {p.name}
                    </div>
                  </div>
                  {#if loading}
                    <RefreshCw
                      class="h-4 w-4 shrink-0 animate-spin"
                      style="color: var(--warn-color);"
                    />
                  {:else if active}
                    <Wifi class="h-4 w-4 shrink-0" style="color: var(--ok-color);" />
                  {/if}
                </div>

                <div class="mt-3.5 flex items-center justify-between gap-2">
                  <div class="flex items-center gap-1.5">
                    <span
                      class="rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase"
                      style="background: var(--chip-bg); color: var(--text-2);"
                    >
                      {p.protocol}
                    </span>
                    <span class="rounded border px-1.5 py-0.5 font-mono text-[9.5px] font-semibold {badge.cls}">
                      {badge.label}
                    </span>
                  </div>

                  <button
                    onclick={(e) => handlePing(p.id, e)}
                    class="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-mono text-[11px] font-semibold transition hover:opacity-80"
                    style="color: {latencyColorVar(ms)};"
                    title="Замерить HTTP 204 пинг"
                  >
                    <Activity
                      class="h-3 w-3 {pingingIds[p.id] ? 'animate-pulse' : ''}"
                      style={pingingIds[p.id] ? 'color: var(--warn-color);' : ''}
                    />
                    {#if pingingIds[p.id]}
                      …
                    {:else if ms === undefined}
                      ping
                    {:else if ms === null}
                      timeout
                    {:else}
                      {ms} ms
                    {/if}
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </section>

      <!-- LIVE TELEMETRY LOG DRAWER -->
      <section class="deck-card reveal overflow-hidden">
        <div class="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5">
          <button
            onclick={() => (logsOpen = !logsOpen)}
            class="inline-flex items-center gap-2 font-mono text-[11.5px] font-semibold tracking-[0.06em] transition hover:opacity-80"
            style="color: var(--text-2);"
          >
            <Terminal class="h-3.5 w-3.5" style="color: var(--accent-text);" />
            LIVE TELEMETRY ({filteredLogs.length})
            {#if logsOpen}
              <ChevronDown class="h-3.5 w-3.5" style="color: var(--text-3);" />
            {:else}
              <ChevronUp class="h-3.5 w-3.5" style="color: var(--text-3);" />
            {/if}
          </button>

          <div class="flex items-center gap-1 font-mono text-[10.5px]">
            {#each ['all', 'info', 'warn', 'error'] as lvl}
              <button
                onclick={() => (logFilter = lvl as 'all' | 'info' | 'warn' | 'error')}
                class="rounded-md px-2 py-0.5 uppercase transition"
                style={logFilter === lvl
                  ? 'background: var(--chip-bg); color: var(--text); font-weight: 600;'
                  : 'color: var(--text-3);'}
              >
                {lvl}
              </button>
            {/each}
            <button
              onclick={() => {
                api.clearLogs();
                logs = [];
              }}
              class="ml-1 rounded-md px-2 py-0.5 transition hover:bg-rose-500/15 hover:text-rose-400"
              style="color: var(--text-3);"
            >
              clear
            </button>
          </div>
        </div>

        {#if logsOpen}
          <div
            class="max-h-52 overflow-y-auto px-4 py-2 font-mono text-[11px] leading-relaxed"
            style="border-top: 1px solid var(--border-inner); background: var(--surface-2);"
          >
            {#if filteredLogs.length === 0}
              <div class="py-3" style="color: var(--text-3);">No log events yet.</div>
            {:else}
              {#each filteredLogs.slice(-120).reverse() as entry}
                <div
                  class="flex gap-2.5 py-0.5"
                  style="border-bottom: 1px solid rgba(148, 163, 184, 0.08);"
                >
                  <span class="shrink-0" style="color: var(--text-3);">{formatLogTime(entry.ts)}</span>
                  <span
                    class="w-11 shrink-0 font-semibold uppercase"
                    style="color: {entry.level === 'error'
                      ? 'var(--err-color)'
                      : entry.level === 'warn'
                        ? 'var(--warn-color)'
                        : 'var(--accent-text)'};"
                  >
                    {entry.level}
                  </span>
                  <span class="w-14 shrink-0" style="color: var(--text-3);">[{entry.source}]</span>
                  <span class="min-w-0 break-all" style="color: var(--text-2);">{entry.message}</span>
                </div>
              {/each}
            {/if}
          </div>
        {/if}
      </section>
    </main>
  </div>
</div>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && showAddForm) showAddForm = false;
  }}
/>

{#if showAddForm}
  <div
    class="deck-modal-backdrop fixed inset-0 z-50 flex items-start justify-center px-4 pt-[10vh]"
    transition:fade={{ duration: 170 }}
    onclick={(e) => {
      if (e.target === e.currentTarget) showAddForm = false;
    }}
    role="presentation"
  >
    <div
      class="deck-modal w-full max-w-[500px] p-5"
      role="dialog"
      aria-modal="true"
      aria-labelledby="add-sub-modal-title"
      transition:fly={{ y: -22, duration: 240, easing: cubicOut }}
    >
      <div class="mb-4 flex items-center justify-between gap-3">
        <div class="flex items-center gap-2.5">
          <Radio class="h-4 w-4 shrink-0" style="color: var(--accent-text);" />
          <h2
            id="add-sub-modal-title"
            class="font-mono text-[12px] font-bold tracking-[0.1em] uppercase"
            style="color: var(--text);"
          >
            Добавить подписку
          </h2>
        </div>
        <button
          type="button"
          onclick={() => (showAddForm = false)}
          class="deck-tool-btn rounded-[10px] p-1.5"
          title="Закрыть (Esc)"
          aria-label="Закрыть"
        >
          <X class="h-4 w-4" />
        </button>
      </div>

      <form onsubmit={handleAddSubscription} class="flex flex-col gap-3">
        <textarea
          bind:value={addInput}
          rows="3"
          required
          placeholder="Вставь URL подписки (Remnawave) или vless:// / hysteria2:// ссылку"
          class="deck-input w-full resize-none rounded-[11px] px-3 py-2.5 font-mono text-xs"
        ></textarea>

        <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <input
            bind:value={addName}
            placeholder="Имя (опц.)"
            class="deck-input rounded-[11px] px-3 py-2 text-xs"
          />
          <select
            bind:value={addUserAgent}
            class="deck-input rounded-[11px] px-2.5 py-2 font-mono text-[11px]"
            title="User-Agent для Remnawave"
          >
            <option value="">Happ/JDeck (XRAY_JSON)</option>
            <option value="v2raytun/2.0.0">v2raytun (Base64 links)</option>
          </select>
        </div>

        <div class="mt-1 flex items-center justify-end gap-2">
          <button
            type="button"
            onclick={() => (showAddForm = false)}
            class="deck-tool-btn rounded-[10px] px-3.5 py-2 font-mono text-xs"
          >
            Отмена
          </button>
          <button
            type="submit"
            disabled={addingSub}
            class="brand-btn rounded-[10px] px-4 py-2 font-mono text-xs font-semibold transition disabled:opacity-50"
          >
            {addingSub ? 'Загрузка…' : 'Импорт'}
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}

{#if toast}
  <div
    class="deck-toast fixed right-5 bottom-5 z-50 flex max-w-[400px] items-center gap-3 rounded-[14px] border px-4 py-3 font-mono text-xs"
    role="status"
    aria-live="polite"
    transition:fly={{ y: 20, duration: 220, easing: cubicOut }}
    style={toast.kind === 'error'
      ? 'border-color: var(--toast-err-border); background: linear-gradient(var(--toast-err-bg), var(--toast-err-bg)), var(--surface); color: var(--toast-err-text);'
      : 'border-color: var(--toast-ok-border); background: linear-gradient(var(--toast-ok-bg), var(--toast-ok-bg)), var(--surface); color: var(--toast-ok-text);'}
  >
    <span class="min-w-0 flex-1 leading-snug">{toast.text}</span>
    <button
      type="button"
      onclick={dismissToast}
      class="shrink-0 rounded-lg p-1 opacity-70 transition hover:bg-black/10 hover:opacity-100"
      title="Закрыть"
      aria-label="Закрыть уведомление"
    >
      <X class="h-3.5 w-3.5" />
    </button>
  </div>
{/if}
