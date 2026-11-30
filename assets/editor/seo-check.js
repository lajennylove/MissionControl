/*!
 * Mission Control's SEO check in the post editor. GPL-2.0-or-later.
 *
 * Under the SEO fields of a post, a box shows a warning when the post's address is redirected,
 * the posts the text mentions by title that it does not link to yet, and the SEO problems the
 * form adds since the post's last save (SEO alerts, reading (a)). Each edit of the title
 * or the content (TinyMCE's content when it is loaded) posts the text to
 * `POST /mc-admin/admin-ajax?action=mc-seo-check` with the form's CSRF token, and shows the answer.
 */
(function () {
  'use strict';

  var timer = null;
  var latest = 0;

  function field(name) {
    return document.querySelector('[data-ignite-field="' + name + '"]');
  }

  function contentText(form) {
    var editor = window.tinymce && window.tinymce.get && window.tinymce.get('content');
    if (editor) {
      return editor.getContent();
    }
    var area = form.querySelector('textarea[name="content"]');
    return area ? area.value : '';
  }

  function fieldValue(name) {
    var wrapper = field(name);
    var input = wrapper && wrapper.querySelector('input, textarea');
    return input ? input.value : '';
  }

  function box(anchor) {
    var existing = document.querySelector('.mc-seo-check');
    if (existing) {
      return existing;
    }
    var element = document.createElement('div');
    element.className = 'mc-seo-check';
    element.setAttribute('aria-live', 'polite');
    anchor.parentNode.insertBefore(element, anchor.nextSibling);
    return element;
  }

  function render(element, answer) {
    element.textContent = '';
    if (answer.problems && answer.problems.length) {
      var heading = document.createElement('p');
      heading.className = 'mc-seo-check-problems';
      heading.textContent = 'New since the last save:';
      element.appendChild(heading);
      var problems = document.createElement('ul');
      answer.problems.forEach(function (message) {
        var item = document.createElement('li');
        item.textContent = message;
        problems.appendChild(item);
      });
      element.appendChild(problems);
    }
    if (answer.redirect) {
      var warning = document.createElement('p');
      warning.className = 'mc-seo-check-warning';
      warning.textContent = answer.redirect;
      element.appendChild(warning);
    }
    if (answer.suggestions && answer.suggestions.length) {
      var title = document.createElement('p');
      title.textContent = 'Link to these posts, which the text mentions by title:';
      element.appendChild(title);
      var list = document.createElement('ul');
      answer.suggestions.forEach(function (s) {
        var item = document.createElement('li');
        var link = document.createElement('a');
        link.href = s.url;
        link.textContent = s.title;
        item.appendChild(link);
        item.appendChild(document.createTextNode(' (' + s.mentions + ' mention' + (s.mentions === 1 ? '' : 's') + ')'));
        list.appendChild(item);
      });
      element.appendChild(list);
    }
  }

  function check(form, anchor) {
    var token = form.querySelector('input[name="_token"]');
    var match = /^\/mc-admin\/([a-z0-9_-]+)\/(new|\d+)(?:\/edit)?\/?$/.exec(window.location.pathname);
    if (!token || !match || !window.fetch || match[1] === 'category' || match[1] === 'tag') {
      return;
    }
    var body = new URLSearchParams();
    body.set('_token', token.value);
    body.set('post_type', match[1]);
    if (match[2] !== 'new') {
      body.set('post', match[2]);
    }
    var title = form.querySelector('input[name="title"]');
    body.set('title', title ? title.value : '');
    body.set('field_mc_seo_title', fieldValue('field_mc_seo_title'));
    body.set('field_mc_seo_description', fieldValue('field_mc_seo_description'));
    body.set('content', contentText(form));
    latest += 1;
    var mine = latest;
    fetch('/mc-admin/admin-ajax?action=mc-seo-check', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: body.toString()
    })
      .then(function (response) {
        return response.ok ? response.json() : null;
      })
      .then(function (answer) {
        if (answer && mine === latest) {
          render(box(anchor), answer);
        }
      })
      .catch(function () {});
  }

  function start() {
    var anchor = field('field_mc_seo_schemas');
    var form = anchor && anchor.closest('form');
    if (!form) {
      return;
    }
    var schedule = function () {
      window.clearTimeout(timer);
      timer = window.setTimeout(function () {
        check(form, anchor);
      }, 600);
    };
    form.addEventListener('input', schedule);
    form.addEventListener('change', schedule);
    check(form, anchor);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
})();
