(() => {
  try {
    const saved = localStorage.getItem('jumble-deck-theme');
    const theme = saved === 'light' || saved === 'dark' ? saved : 'dark';
    document.documentElement.dataset.theme = theme;
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute('content', theme === 'light' ? '#d8e2f3' : '#0c1122');
  } catch {}
})();
