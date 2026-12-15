/*!
 * Mission Control's media library grid (Task A8). GPL-2.0-or-later.
 *
 * WordPress's Media Library in its grid mode: the attachments as thumbnails (each with its
 * alternative text as its `alt`), newest first, 80 at a time, a type filter and a search, "Showing X of Y media items" and the
 * "Load more" button WordPress shows since 5.8 (its infinite scrolling is off by default,
 * `media_library_infinite_scrolling`), and the attachment details panel of the selected item,
 * with its edit link and Delete permanently. The page (`/mc-admin/attachment`) is Mission Control's; the
 * items come from `admin-ajax?action=query-attachments`, as the Add Media picker reads
 * them. Every value is written as text, never as HTML.
 */
(function () {
  'use strict';

  var root = document.getElementById('mc-media-grid');
  if (!root || !window.fetch) {
    return;
  }
  var ajax = root.getAttribute('data-ajax');
  var admin = root.getAttribute('data-admin');
  var token = root.getAttribute('data-token');
  var list = root.querySelector('.mc-grid-items');
  var more = root.querySelector('.mc-grid-more');
  var status = root.querySelector('.mc-grid-status');
  var count = root.querySelector('.mc-grid-count');
  var search = root.querySelector('#mc-grid-search');
  var filter = root.querySelector('#mc-grid-filter');
  var details = root.querySelector('.mc-grid-details');
  // WordPress's media grid asks for 80 at a time (`wp.media.model.Query`); the page says how many.
  var PER_PAGE = parseInt(root.getAttribute('data-per-page') || '80', 10) || 80;
  var page = 0;
  var totalPages = 1;
  var total = 0;
  var query = '';
  /** The type filter (`image`, `audio`, `video`), or '' for every type. */
  var type = filter ? filter.value : '';
  var items = {};
  /** The latest request: an older answer that arrives later is dropped. */
  var latest = 0;
  /** Whether the next page's first item takes the focus (a "Load more" press). */
  var focusNew = false;

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  /** The URL of the thumbnail an item shows: its `thumbnail` size, or the file for an image. */
  function thumbnail(item) {
    var sizes = item.sizes || {};
    var size = sizes.thumbnail || sizes.medium || sizes.full;
    return size && size.url ? size.url : null;
  }

  function load(reset) {
    if (reset) {
      page = 0;
      totalPages = 1;
      total = 0;
      items = {};
      list.textContent = '';
      count.textContent = '';
    }
    if (page >= totalPages) {
      return;
    }
    page += 1;
    var request = ++latest;
    var url = new URL(ajax, document.baseURI);
    url.searchParams.set('action', 'query-attachments');
    url.searchParams.set('page', String(page));
    url.searchParams.set('per_page', String(PER_PAGE));
    // "Load more" asks for the next page of the same search and filter.
    if (query) {
      url.searchParams.set('search', query);
    }
    if (type) {
      url.searchParams.set('type', type);
    }
    status.textContent = 'Loading…';
    more.hidden = true;
    fetch(url.href, { credentials: 'same-origin', headers: { Accept: 'application/json' } })
      .then(function (response) {
        if (request === latest) {
          totalPages = parseInt(response.headers.get('X-MC-TotalPages') || '1', 10) || 1;
          total = parseInt(response.headers.get('X-MC-Total') || '0', 10) || 0;
        }
        return response.json();
      })
      .then(function (body) {
        if (request !== latest) {
          return;
        }
        if (!body || !body.success) {
          failed();
          return;
        }
        var first = null;
        body.data.forEach(function (item) {
          var button = add(item);
          first = first || button;
        });
        status.textContent = list.children.length ? '' : 'No media items found.';
        more.hidden = page >= totalPages;
        // WordPress's count under the grid (`load-more-count`).
        count.textContent = list.children.length
          ? 'Showing ' + list.children.length + ' of ' + Math.max(total, list.children.length) +
            ' media items'
          : '';
        if (focusNew && first) {
          // After "Load more", the focus goes to the first item it loaded, as WordPress's
          // "Jump to first loaded item" does.
          first.focus();
        }
        focusNew = false;
      })
      .catch(function () {
        if (request === latest) {
          failed();
        }
      });
  }

  /** A page that could not be read: the message, and Load more to try it again. */
  function failed() {
    page -= 1;
    status.textContent = 'The media library could not be loaded.';
    more.hidden = false;
  }

  function add(item) {
    items[item.id] = item;
    var cell = el('li', 'mc-grid-item');
    var button = el('button', 'mc-grid-thumb');
    button.type = 'button';
    button.setAttribute('aria-label', item.title || item.filename || ('#' + item.id));
    var src = thumbnail(item);
    if (src) {
      var img = el('img');
      img.src = src;
      // The alternative text, as the owner asked (WordPress's grid writes `alt=""`).
      img.alt = item.alt || '';
      img.loading = 'lazy';
      button.appendChild(img);
    } else {
      button.appendChild(el('span', 'mc-grid-file', item.filename));
    }
    button.addEventListener('click', function () {
      show(item.id, button);
    });
    cell.appendChild(button);
    list.appendChild(cell);
    return button;
  }

  /** WordPress's attachment details: the item's facts, its links, and Delete permanently. */
  function show(id, from) {
    var item = items[id];
    if (!item) {
      return;
    }
    Array.prototype.forEach.call(list.querySelectorAll('.mc-grid-thumb'), function (b) {
      b.setAttribute('aria-pressed', b === from ? 'true' : 'false');
    });
    details.textContent = '';
    details.hidden = false;
    var heading = el('h2', null, 'Attachment details');
    heading.tabIndex = -1;
    details.appendChild(heading);
    var close = el('button', 'mc-grid-close', 'Close');
    close.type = 'button';
    close.addEventListener('click', function () {
      hide(from);
    });
    details.appendChild(close);
    var src = thumbnail(item);
    if (src && item.type === 'image') {
      var img = el('img', 'mc-grid-preview');
      img.src = (item.sizes && item.sizes.medium && item.sizes.medium.url) || src;
      img.alt = item.alt || '';
      details.appendChild(img);
    }
    if (item.avatar) {
      // A user's profile picture, which stays in the library with the other files.
      details.appendChild(el('p', 'mc-avatar-label', 'Avatar'));
    }
    var facts = el('dl', 'mc-grid-facts');
    // `always` keeps the row when the value is empty: WordPress's attachment details show the
    // Alternative Text, Caption and Description fields whether or not they are filled.
    var fact = function (label, value, always) {
      var empty = value === undefined || value === null || value === '';
      if (empty && !always) {
        return;
      }
      facts.appendChild(el('dt', null, label));
      facts.appendChild(el('dd', null, empty ? '' : value));
    };
    fact('Uploaded on', item.dateFormatted);
    fact('Uploaded by', item.authorName);
    fact('File name', item.filename);
    fact('File type', item.mime);
    fact('File size', item.filesizeHumanReadable);
    var full = item.sizes && item.sizes.full;
    if (full && full.width && full.height) {
      fact('Dimensions', full.width + ' by ' + full.height + ' pixels');
    }
    fact('Title', item.title, true);
    fact('Alternative Text', item.alt, true);
    fact('Caption', item.caption, true);
    fact('Description', item.description, true);
    details.appendChild(facts);
    var url = el('input', 'mc-grid-url');
    url.type = 'text';
    url.readOnly = true;
    url.id = 'mc-grid-url';
    url.value = item.url || '';
    var label = el('label', null, 'File URL:');
    label.htmlFor = 'mc-grid-url';
    details.appendChild(label);
    details.appendChild(url);
    var links = el('p', 'mc-grid-links');
    var edit = el('a', null, 'Edit more details');
    edit.href = item.editLink || (admin + '/attachment/' + item.id + '/edit');
    links.appendChild(edit);
    if (item.url) {
      links.appendChild(document.createTextNode(' | '));
      // WordPress's label when attachment pages are off, its default since 6.4
      // (`tmpl-attachment-details-two-column`); the file opens in a new tab.
      var view = el('a', 'mc-grid-view', 'View media file');
      view.href = item.url;
      view.target = '_blank';
      view.rel = 'noopener';
      links.appendChild(view);
    }
    details.appendChild(links);
    var form = el('form', 'mc-grid-delete');
    form.method = 'post';
    form.action = admin + '/attachment/' + item.id + '/delete';
    var hidden = el('input');
    hidden.type = 'hidden';
    hidden.name = '_token';
    hidden.value = token;
    form.appendChild(hidden);
    var remove = el('button', 'mc-grid-remove', 'Delete permanently');
    remove.type = 'submit';
    form.appendChild(remove);
    form.addEventListener('submit', function (event) {
      // WordPress's confirmation for a permanent delete.
      if (!window.confirm('You are about to permanently delete this item from your site.\nThis action cannot be undone.\n\'Cancel\' to stop, \'OK\' to delete.')) {
        event.preventDefault();
      }
    });
    details.appendChild(form);
    heading.focus();
  }

  /** Closes the details and gives the focus back to the item. */
  function hide(from) {
    details.hidden = true;
    if (from) {
      from.setAttribute('aria-pressed', 'false');
      from.focus();
    }
  }

  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape' && !details.hidden) {
      hide(list.querySelector('.mc-grid-thumb[aria-pressed="true"]'));
    }
  });

  more.addEventListener('click', function () {
    focusNew = true;
    load(false);
  });
  var timer = null;
  function searchNow() {
    window.clearTimeout(timer);
    var typed = search.value.trim();
    // As WordPress's search (`wp.media.view.Search`): two characters or more, else no search.
    if (typed.length < 2) {
      typed = '';
    }
    if (typed === query) {
      return;
    }
    query = typed;
    details.hidden = true;
    load(true);
  }
  search.addEventListener('input', function () {
    window.clearTimeout(timer);
    timer = window.setTimeout(searchNow, 300);
  });
  search.addEventListener('search', searchNow);
  if (filter) {
    filter.addEventListener('change', function () {
      type = filter.value;
      details.hidden = true;
      load(true);
    });
  }
  search.addEventListener('keydown', function (event) {
    if (event.key === 'Enter') {
      event.preventDefault();
      searchNow();
    }
  });
  load(true);
}());
