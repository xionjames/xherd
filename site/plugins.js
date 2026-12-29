// The plugins that live outside this repository, read from GitHub. What it
// returns was written by other people: it is only ever set as text, and links
// are only followed to github.com.
(() => {
  const OWN = 'xionjames/xherd-plugins';

  const item = (list, name, url, text, tag) => {
    const li = document.createElement('li');
    const strong = document.createElement('strong');
    const a = document.createElement('a');
    a.textContent = name;
    if (url.startsWith('https://github.com/')) a.href = url;
    strong.append(a);
    if (tag) {
      const span = document.createElement('span');
      span.className = 'tag';
      span.textContent = tag;
      strong.append(span);
    }
    li.append(strong, text || '');
    list.append(li);
  };

  const load = async (id, url, fill) => {
    const list = document.getElementById(id + '-list');
    const status = document.getElementById(id + '-status');
    try {
      const res = await fetch(url);
      if (!res.ok) throw new Error(res.status);
      fill(list, await res.json());
      if (list.children.length) status.hidden = true;
      else status.textContent = 'None yet.';
    } catch {
      status.textContent = 'Could not load this list from GitHub. ';
      const a = document.createElement('a');
      a.href = id === 'extra' ? 'https://github.com/' + OWN : 'https://github.com/topics/xherd-plugin';
      a.textContent = 'Open it there';
      status.append(a, '.');
    }
  };

  load('extra', `https://raw.githubusercontent.com/${OWN}/main/xherd-catalog.json`, (list, data) => {
    for (const p of data.plugins) {
      item(list, p.name, `${p.url}/tree/main/${p.path || ''}`, p.description, p.kind);
    }
  });

  load('community', 'https://api.github.com/search/repositories?q=topic:xherd-plugin&per_page=100', (list, data) => {
    for (const r of data.items) {
      if (r.full_name !== OWN) item(list, r.full_name, r.html_url, r.description, `★ ${r.stargazers_count}`);
    }
  });
})();
