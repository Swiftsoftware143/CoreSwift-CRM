/* CoreSwift console module: canvas (CARD 22, kanban t_46b01067)
 *
 * The Automation canvas: a block map where a flow is blocks joined by lines — a start block
 * (a contact created, a tag added, a form submitted, a booking, a deal stage, a link clicked, a
 * score band, a date), logic and waits, and the actions (email, text, tag, field, stage, task,
 * owner, team alert, webhook, Agent Hub, IncentiveSwift). Plus the template library and the
 * existing rules moved onto the canvas.
 *
 * The screen itself is served by the app at /automations/canvas/ (crates/flow-canvas; the fix
 * for the flow-canvas crate's UI) and talks to /api/automations with this console's own
 * session. It lives in an iframe so the canvas keeps its own keyboard, drag and zoom handling
 * without fighting the console shell, while staying on the same origin (same sign-in, same
 * X-Frame-Options: SAMEORIGIN).
 */
function canvasTabShell() {
  var head = (typeof pageHeader === 'function')
    ? pageHeader('Automation canvas',
        'Build an automation by connecting blocks: a start, then the steps joined by lines. Nothing runs until you publish it and switch it on.')
    : '<div class="page-header"><h2>Automation canvas</h2></div>';
  return head +
    '<div class="card" style="overflow:hidden"><div class="card-body" style="padding:0">' +
    '<iframe id="csCanvasFrame" title="Automation canvas" src="/automations/canvas/" ' +
    'style="display:block;width:100%;height:calc(100vh - 150px);min-height:620px;border:0;' +
    'background:var(--bg-primary,#111318);border-radius:12px"></iframe>' +
    '</div></div>';
}

TAB_RENDERERS['canvas'] = canvasTabShell;

/* The iframe loads the screen on its own; there is nothing to fetch here. */
function canvasTabLoad() {}

TAB_LOADERS['canvas'] = canvasTabLoad;
