/* CoreSwift ADMIN console module: webhooks
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
TAB_RENDERERS['webhooks'] = () => {
    return pageHeader('Webhooks', 'Outbound webhook endpoints are configured per workspace') +
    card('🔗 Where this is configured',
      '<p style="color:var(--text-secondary)">Each workspace registers its own outbound endpoints, ' +
      'signing secret and event subscriptions in the tenant console: <strong>app.coreswiftcrm.com → ' +
      'Settings → Webhooks</strong>. Delivery is Enterprise-only — the workspace\'s plan must include ' +
      'the <code>webhooks</code> module or the server answers HTTP 402.</p>' +
      '<p style="color:var(--text-secondary)">There is no platform-wide list: every route reads and ' +
      'writes the signed-in workspace\'s own rows, so an operator cannot see or edit another ' +
      'workspace\'s endpoints from here.</p>' +
      '<p style="color:var(--text-secondary)">The API itself is documented in the guide: ' +
      '<code>GET/POST /api/integrations/webhooks</code>, <code>PATCH/DELETE ' +
      '/api/integrations/webhooks/:id</code>.</p>',
      '<a class="btn btn-primary" href="https://app.coreswiftcrm.com/" target="_blank" rel="noopener">Open the workspace console</a>');
  };
