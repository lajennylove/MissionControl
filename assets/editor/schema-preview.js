/*!
 * Mission Control's live preview of the schema editor. GPL-2.0-or-later.
 *
 * Under the schemas field of a post or term form, a box shows the JSON-LD the site would print
 * for the schemas as the form holds them, saved or not. Each edit sends the form's schema inputs
 * to the server (`POST /mc-admin/admin-ajax?action=mc-schema-preview`, with the session's CSRF
 * token), which builds the field's value as the panel does on a save and the JSON-LD for the
 * page as the front end does. The JSON is written as text, never as HTML. The panel's buttons
 * that add, move and delete a row show the form again without leaving the page; the preview
 * follows them.
 */
(function () {
  'use strict';

  var api = window.mcEditor = window.mcEditor || {};
  if (api.schemaPreview) {
    return;
  }
  api.schemaPreview = true;

  var NAME = 'field_mc_seo_schemas';
  var box = null;
  var out = null;
  var timer = null;
  var latest = 0;

  function host() {
    return document.querySelector('[data-ignite-field="' + NAME + '"]');
  }

  function ensureBox() {
    var field = host();
    if (!field) {
      return false;
    }
    if (box && box.parentNode === field.parentNode && box.previousElementSibling === field) {
      return true;
    }
    if (!box) {
      box = document.createElement('div');
      box.className = 'mc-schema-preview';
      box.style.marginTop = '1rem';
      var heading = document.createElement('div');
      heading.className = 'ig-label';
      heading.style.fontWeight = '600';
      heading.textContent = 'JSON-LD preview';
      out = document.createElement('pre');
      out.setAttribute('aria-live', 'polite');
      out.style.cssText = 'max-height:24rem;overflow:auto;white-space:pre-wrap;word-break:break-word;' +
        'padding:.75rem;border:1px solid rgba(128,128,128,.45);border-radius:4px;' +
        'background:rgba(128,128,128,.06);font-size:12px;margin:.25rem 0 0';
      box.appendChild(heading);
      box.appendChild(out);
    }
    field.parentNode.insertBefore(box, field.nextSibling);
    return true;
  }

  function schemaInputs(form) {
    var body = new URLSearchParams();
    new FormData(form).forEach(function (value, key) {
      if (typeof value === 'string' && (key === NAME || key.indexOf(NAME + '[') === 0)) {
        body.append(key, value);
      }
    });
    return body.toString();
  }

  function refresh() {
    if (!ensureBox()) {
      return;
    }
    var field = host();
    var form = field.closest('form');
    var token = form && form.querySelector('input[name="_token"]');
    var match = /^\/mc-admin\/([a-z0-9_-]+)\/(new|\d+)(?:\/edit)?\/?$/.exec(window.location.pathname);
    if (!form || !token || !match || !window.fetch) {
      return;
    }
    var isPost = !!form.querySelector('[data-ignite-field="status"]');
    var body = new URLSearchParams();
    body.set('_token', token.value);
    body.set('schemas_form', schemaInputs(form));
    if (isPost) {
      body.set('post_type', match[1]);
      if (match[2] !== 'new') {
        body.set('post', match[2]);
      }
      var title = form.querySelector('input[name="title"]');
      if (title) {
        body.set('title', title.value);
      }
    } else {
      body.set('taxonomy', match[1]);
      if (match[2] !== 'new') {
        body.set('term', match[2]);
      }
    }
    latest += 1;
    var mine = latest;
    fetch('/mc-admin/admin-ajax?action=mc-schema-preview', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: body.toString()
    }).then(function (response) {
      return response.ok ? response.json() : Promise.reject(new Error(String(response.status)));
    }).then(function (answer) {
      if (mine === latest) {
        out.textContent = answer.schemas && answer.schemas.length ?
          JSON.stringify(answer.schemas, null, 2) :
          'No schema yet. Add one above and its JSON-LD shows here.';
      }
    }).catch(function () {
      if (mine === latest) {
        out.textContent = 'The preview is not available right now.';
      }
    });
  }

  function later() {
    window.clearTimeout(timer);
    timer = window.setTimeout(refresh, 350);
  }

  function start() {
    if (!host()) {
      return;
    }
    document.addEventListener('input', later, true);
    document.addEventListener('change', later, true);
    if (window.MutationObserver) {
      // The panel shows the form again after a row is added, moved or deleted.
      new MutationObserver(function () {
        if (host() && !(box && box.isConnected)) {
          later();
        }
      }).observe(document.body, { childList: true, subtree: true });
    }
    refresh();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
}());
