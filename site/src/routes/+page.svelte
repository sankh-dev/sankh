<script lang="ts">
	import { onMount } from 'svelte';
	import { asset, resolve } from '$app/paths';
	import CopyCommand from '#lib/CopyCommand.svelte';
	import { GITHUB_URL } from '#lib/docs.ts';

	let { data } = $props();

	const INSTALL = 'curl -fsSL https://sankh.dev/install.sh | sh';
	const RELEASE = `${GITHUB_URL}/releases/latest/download`;
	const WINDOWS_CLI = `powershell -ExecutionPolicy Bypass -c "irm ${RELEASE}/sankh-installer.ps1 | iex"`;

	type Product = 'cli' | 'app';
	type OsId = 'mac' | 'windows' | 'linux';

	interface Offer {
		command?: string;
		prompt?: string;
		download?: { label: string; href: string };
		alt?: { label: string; href: string };
		instruction: string;
	}

	const osOptions: { id: OsId; label: string }[] = [
		{ id: 'mac', label: 'macOS' },
		{ id: 'windows', label: 'Windows' },
		{ id: 'linux', label: 'Linux' }
	];

	const cliUnix: Offer = {
		command: INSTALL,
		instruction: 'Installs the sankh command in ~/.local/bin. No root required.'
	};

	const offers: Record<Product, Record<OsId, Offer>> = {
		cli: {
			mac: cliUnix,
			linux: cliUnix,
			windows: {
				command: WINDOWS_CLI,
				prompt: '>',
				instruction: 'Installs sankh.exe and adds it to your PATH. No shell or curl needed.'
			}
		},
		app: {
			mac: {
				download: { label: 'Download for Mac', href: `${RELEASE}/Sankh-macos-aarch64.dmg` },
				alt: { label: 'Intel Mac', href: `${RELEASE}/Sankh-macos-x64.dmg` },
				instruction: 'Open the disk image and drag Sankh to Applications. The first time, right-click the app and choose Open.'
			},
			windows: {
				download: { label: 'Download for Windows', href: `${RELEASE}/Sankh-windows-setup.exe` },
				instruction: 'Run the setup. If SmartScreen appears, choose More info, then Run anyway.'
			},
			linux: {
				download: { label: 'Download for Linux', href: `${RELEASE}/Sankh-linux-amd64.deb` },
				instruction: 'Then install it with sudo apt install ./Sankh-linux-amd64.deb.'
			}
		}
	};

	let product = $state<Product>('app');
	let os = $state<OsId>('linux');
	let detected = $state<OsId | null>(null);
	let offer = $derived(offers[product][os]);

	onMount(() => {
		const ua = navigator.userAgent;
		const found: OsId | null = /Windows/i.test(ua)
			? 'windows'
			: /Mac OS X|Macintosh/i.test(ua)
				? 'mac'
				: /Linux/i.test(ua)
					? 'linux'
					: null;
		detected = found;
		if (found) os = found;
	});

	const runLines = [
		{ name: 'Log in', status: 200, ms: 38, path: 'auth/01-login.sh', capture: 'TOKEN=***' },
		{ name: 'List pets', status: 200, ms: 6, path: 'pets/01-list.sh' },
		{ name: 'Create pet', status: 201, ms: 7, path: 'pets/02-create.sh', capture: 'PET_ID=1' },
		{ name: 'Get pet', status: 200, ms: 5, path: 'pets/03-get.sh' },
		{ name: 'Delete pet', status: 204, ms: 5, path: 'pets/04-delete.sh' },
		{ name: 'Deleted pet is gone', status: 404, ms: 4, path: 'pets/05-get-deleted.sh' }
	];

</script>

<svelte:head>
	<title>Sankh: plain-file API requests for CI and your browser</title>
	<meta
		name="description"
		content="Sankh is a lightweight request manager. A collection is a git folder of curl scripts; one binary runs them in CI or serves a local web UI, and a desktop app opens the same UI in a native window."
	/>
	<meta property="og:title" content="Sankh: blow the conch, run your APIs" />
	<meta
		property="og:description"
		content="API collections as plain .sh files. Run them in CI, in a local web UI, or in the desktop app."
	/>
	<meta property="og:url" content="https://sankh.dev/" />
	<link rel="canonical" href="https://sankh.dev/" />
</svelte:head>

<section class="hero">
	<div class="wrap hero-grid">
		<div class="hero-copy">
			<img class="hero-logo" src={asset('logo.svg')} alt="Sankh logo" width="72" height="72" />
			<h1>Blow the conch.<br /><span>Run your APIs.</span></h1>
			<p class="lede">
				Sankh is a very lightweight request manager. A collection is a plain folder of <code>.sh</code>
				files, each holding one <code>curl</code> command. One binary runs them in CI or serves a small
				web UI, and the desktop app opens the same UI in a native window.
			</p>
			<div class="picker">
				<div class="segments" role="group" aria-label="What to install">
					<button type="button" class={{ on: product === 'cli' }} aria-pressed={product === 'cli'} onclick={() => (product = 'cli')}>
						CLI
					</button>
					<button type="button" class={{ on: product === 'app' }} aria-pressed={product === 'app'} onclick={() => (product = 'app')}>
						Desktop app
					</button>
				</div>
				<div class="segments" role="group" aria-label="Operating system">
					{#each osOptions as opt (opt.id)}
						<button type="button" class={{ on: os === opt.id }} aria-pressed={os === opt.id} onclick={() => (os = opt.id)}>
							{opt.label}
							{#if detected === opt.id}<span class="yours">Your system</span>{/if}
						</button>
					{/each}
				</div>
			</div>
			{#if offer.command}
				<CopyCommand command={offer.command} prompt={offer.prompt} />
			{/if}
			{#if offer.download}
				<div class="cta">
					<a class="btn primary" href={offer.download.href} rel="external">{offer.download.label}</a>
					{#if offer.alt}
						<a class="btn" href={offer.alt.href} rel="external">{offer.alt.label}</a>
					{/if}
				</div>
			{/if}
			<p class="hint">{offer.instruction}</p>
			<p class="more hero-more">
				<a href={resolve('/docs/[slug]', { slug: 'quickstart' })}>Get started</a>
				<a href={resolve('/docs/[slug]', { slug: 'install' })}>Install guide</a>
				<a href={GITHUB_URL} rel="external">GitHub</a>
			</p>
		</div>
		<div class="hero-code" aria-label="Example request file">
			<div class="file-tab">pets/02-create.sh</div>
			{@html data.requestFile}
		</div>
	</div>
</section>

<section class="section">
	<div class="wrap">
		<h2>A collection is a folder of curl</h2>
		<p class="section-lede">
			Annotations live in comments, so every file is still a curl command you can run on its own.
			Sankh never runs it: it reads the command and sends the request itself.
			Your API collection is a git repo that runs anywhere. The UI is optional.
		</p>
		<div class="split">
			<div class="stack">
				<div class="caption">Layout</div>
				{@html data.layout}
				<div class="caption">Works without Sankh</div>
				{@html data.standalone}
			</div>
			<div class="stack">
				<div class="caption">sankh run</div>
				<pre class="terminal"><code
						><span class="dim">$</span> sankh run examples/petstore --env dev
<b>sankh · petstore · env dev</b> <span class="dim">(6 requests)</span>
{#each runLines as line (line.path)}<span class="ok">✓</span> {line.name}  <span class="dim"
								>{line.status}  {line.ms}ms  {line.path}</span
							>
{#if line.capture}    <span class="dim">captured {line.capture}</span>
{/if}{/each}
<span class="ok">6 passed</span>  <span class="dim">72ms</span></code
					></pre>
			</div>
		</div>
	</div>
</section>

<section class="section">
	<div class="wrap">
		<h2>Run it in CI, a browser, or a window</h2>
		<div class="cards">
			<article class="card">
				<h3>Built for CI</h3>
				<p>
					<code>sankh run</code> filters by folder and tag, writes JUnit or JSON reports, and exits
					non-zero on failure. Values captured from one response feed the next request.
				</p>
			</article>
			<article class="card">
				<h3>An optional web UI</h3>
				<p>
					<code>sankh serve</code> opens a file tree, form and raw editors, and live results. The server
					runs the requests, not the browser, so there are no CORS workarounds.
				</p>
			</article>
			<article class="card">
				<h3>A desktop app</h3>
				<p>
					The same UI in a native window for macOS, Windows and Linux, with a native folder picker.
					It edits the same files and runs requests on your machine.
					<a href={resolve('/docs/[slug]', { slug: 'desktop' })}>Download</a>
				</p>
			</article>
		</div>
		<figure class="shot">
			<img
				src={asset('serve.png')}
				alt="The Sankh web UI showing the petstore collection, the Create pet request editor, and a passing run"
				width="1440"
				height="740"
				loading="lazy"
			/>
			<figcaption><code>sankh serve examples/petstore</code></figcaption>
		</figure>
	</div>
</section>

<section class="section">
	<div class="wrap">
		<h2>All your collections, side by side</h2>
		<p class="section-lede">
			Plain files in git, no proprietary export format. Keep several collections open at once, each
			with its own environments and captured values.
		</p>
		<div class="cards">
			<article class="card">
				<h3>Workspaces</h3>
				<p>
					<code>sankh workspace add</code> keeps folders in your workspace, so plain
					<code>sankh serve</code> and the desktop app open them all. Removing one only unlinks it.
				</p>
			</article>
			<article class="card">
				<h3>Scratch</h3>
				<p>
					A built-in collection for trying requests without a folder. Paste a <code>curl</code> command,
					run it, and <strong>Copy to</strong> a real collection when it is worth keeping.
				</p>
			</article>
			<article class="card">
				<h3>Import</h3>
				<p>
					<code>sankh import postman</code> and <code>sankh import openapi</code> turn a collection or an
					OpenAPI 3 document into <code>.sh</code> files, from a file or an <code>https</code> URL.
					Secrets never reach disk.
				</p>
			</article>
		</div>
		<p class="more">
			<a href={resolve('/docs/[slug]', { slug: 'workspaces' })}>Workspaces and Scratch</a>
			<span class="dim">·</span>
			<a href={resolve('/docs/[slug]', { slug: 'import' })}>Importing a collection</a>
		</p>
	</div>
</section>

<section class="section">
	<div class="wrap split">
		<div>
			<h2>Drop it into any pipeline</h2>
			<p class="section-lede">
				Install with one line, run the smoke folder, publish a JUnit report. Exit codes tell your CI
				exactly what went wrong.
			</p>
			<table class="exit">
				<thead><tr><th>Exit</th><th>Meaning</th></tr></thead>
				<tbody>
					<tr><td>0</td><td>All requests passed, or were skipped</td></tr>
					<tr><td>1</td><td>An assertion or capture failed</td></tr>
					<tr><td>2</td><td>A file has an error; nothing was sent</td></tr>
					<tr><td>3</td><td>A request could not be sent (DNS, TLS, timeout)</td></tr>
				</tbody>
			</table>
		</div>
		<div class="stack">
			<div class="caption">GitHub Actions</div>
			{@html data.ci}
			<a href={resolve('/docs/[slug]', { slug: 'ci' })}>More on running in CI</a>
		</div>
	</div>
</section>

<section class="section">
	<div class="wrap">
		<h2>Safe by default</h2>
		<div class="cards">
			<article class="card">
				<h3>Files never execute</h3>
				<p>
					No shell, no <code>curl</code> process. Sankh parses each command, rejects pipes and unknown
					flags with a precise error, and checks every file before sending anything.
				</p>
			</article>
			<article class="card">
				<h3>Secrets redacted</h3>
				<p>
					Values of variables named like <code>TOKEN</code>, <code>SECRET</code>, <code>KEY</code> or
					<code>PASSWORD</code> are replaced with <code>***</code> in CLI output, CI reports, and MCP
					results.
				</p>
			</article>
			<article class="card">
				<h3>Local first, no telemetry</h3>
				<p>
					The UI binds to <code>127.0.0.1</code> and rejects foreign hosts and cross-origin calls. Sankh
					makes no network requests other than the ones in your files.
				</p>
			</article>
		</div>
		<p class="more">
			<a href={resolve('/docs/[slug]', { slug: 'secrets-safety' })}>Secrets and safety</a>
		</p>
	</div>
</section>

<style>
	.hero {
		padding: 72px 0 56px;
		background:
			radial-gradient(900px 400px at 15% -10%, color-mix(in srgb, var(--accent) 22%, transparent), transparent),
			var(--bg);
		border-bottom: 1px solid var(--border);
	}

	.hero-grid {
		display: grid;
		grid-template-columns: minmax(0, 1.05fr) minmax(0, 1fr);
		gap: 48px;
		align-items: center;
	}

	/* A nowrap install command must scroll inside its box, not widen this grid
	   until the sample file is squeezed off the page. */
	.hero-grid > * {
		min-width: 0;
	}

	.hero-logo {
		display: block;
		margin-bottom: 20px;
	}

	h1 {
		margin: 0 0 18px;
		font-size: clamp(38px, 6vw, 58px);
		line-height: 1.05;
		letter-spacing: -0.02em;
	}

	h1 span {
		color: var(--accent);
	}

	.lede {
		margin: 0 0 24px;
		color: var(--muted);
		font-size: 18px;
		max-width: 34em;
	}

	.picker {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 8px;
		margin-bottom: 16px;
	}

	.segments {
		display: inline-flex;
		flex-wrap: wrap;
		gap: 2px;
		padding: 3px;
		border: 1px solid var(--border);
		border-radius: 10px;
		background: var(--panel);
	}

	.segments button {
		border: 0;
		background: transparent;
		color: var(--muted);
		padding: 7px 12px;
		border-radius: 7px;
		font: 600 13px/1.2 var(--sans);
		cursor: pointer;
	}

	.segments button.on {
		background: var(--panel-2);
		color: var(--text);
	}

	.yours {
		margin-left: 6px;
		color: var(--ok);
		font-size: 11px;
		font-weight: 600;
	}

	.hint {
		margin: 12px 0 0;
		color: var(--muted);
		font-size: 14px;
		max-width: 36em;
	}

	.hero-more {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 16px;
	}

	.hero-more a {
		margin: 0;
	}

	.cta {
		display: flex;
		flex-wrap: wrap;
		gap: 12px;
		align-items: center;
		margin-top: 4px;
	}

	.hero-code {
		min-width: 0;
		box-shadow: 0 20px 60px rgb(0 0 0 / 0.35);
		border-radius: 10px;
	}

	.file-tab {
		display: inline-block;
		padding: 6px 14px;
		font: 12px var(--mono);
		color: var(--muted);
		background: var(--panel);
		border: 1px solid var(--border);
		border-bottom: 0;
		border-radius: 8px 8px 0 0;
	}

	.hero-code :global(pre) {
		border-top-left-radius: 0;
	}

	.section {
		padding: 72px 0 0;
	}

	h2 {
		margin: 0 0 12px;
		font-size: 30px;
		letter-spacing: -0.01em;
	}

	.section-lede {
		margin: 0 0 28px;
		color: var(--muted);
		max-width: 44em;
	}

	.split {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 32px;
		align-items: start;
	}

	.split > :global(*) {
		min-width: 0;
	}

	.stack {
		display: flex;
		flex-direction: column;
		gap: 10px;
		min-width: 0;
	}

	.caption {
		color: var(--muted);
		font: 600 12px/1 var(--sans);
		text-transform: uppercase;
		letter-spacing: 0.06em;
	}

	.stack .caption:not(:first-child) {
		margin-top: 12px;
	}

	.terminal {
		font-size: 13.5px;
		white-space: pre;
	}

	.terminal b {
		font-weight: 700;
	}

	.dim {
		color: var(--muted);
	}

	.ok {
		color: var(--ok);
	}

	.cards {
		display: grid;
		grid-template-columns: repeat(3, 1fr);
		gap: 20px;
		margin-top: 24px;
	}

	.card {
		padding: 22px;
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: 12px;
	}

	.card h3 {
		margin: 0 0 8px;
		font-size: 18px;
	}

	.card p {
		margin: 0;
		color: var(--muted);
		font-size: 15px;
	}

	.shot {
		margin: 32px 0 0;
	}

	.shot img {
		display: block;
		width: 100%;
		height: auto;
		border: 1px solid var(--border);
		border-radius: 12px;
		box-shadow: 0 20px 60px rgb(0 0 0 / 0.35);
	}

	.shot figcaption {
		margin-top: 10px;
		text-align: center;
		color: var(--muted);
		font-size: 14px;
	}

	.exit {
		border-collapse: collapse;
		font-size: 15px;
	}

	.exit th,
	.exit td {
		text-align: left;
		padding: 8px 18px 8px 0;
		border-bottom: 1px solid var(--border);
	}

	.exit th {
		color: var(--muted);
		font-weight: 600;
	}

	.exit td:first-child {
		font-family: var(--mono);
		color: var(--accent);
	}

	.more {
		margin: 20px 0 0;
	}

	@media (max-width: 860px) {
		.hero-grid,
		.split,
		.cards {
			grid-template-columns: minmax(0, 1fr);
		}

		.hero {
			padding-top: 48px;
		}
	}

	@media (max-width: 560px) {
		.hero {
			padding: 32px 0 40px;
		}

		.hero-grid {
			gap: 36px;
		}

		.hero-logo {
			width: 56px;
			height: 56px;
			margin-bottom: 16px;
		}

		.lede {
			font-size: 16px;
		}

		.cta .btn {
			flex: 1 1 0;
			justify-content: center;
			padding: 12px 14px;
			white-space: nowrap;
		}

		.section {
			padding-top: 56px;
		}

		h2 {
			font-size: 25px;
		}

		.section-lede {
			margin-bottom: 20px;
		}

		.terminal {
			font-size: 12.5px;
		}

		.card {
			padding: 18px;
		}

		.exit {
			width: 100%;
		}

		.exit th,
		.exit td {
			padding-right: 12px;
		}
	}
</style>
