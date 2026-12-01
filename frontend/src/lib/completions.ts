import type { Completion, CompletionContext, CompletionResult } from '@codemirror/autocomplete';
import type { VarOption } from './vars';

const ANNOTATIONS: Completion[] = [
	{ label: '@name', detail: 'display name', apply: '@name ' },
	{ label: '@description', detail: 'notes', apply: '@description ' },
	{ label: '@tags', detail: 'space-separated labels', apply: '@tags ' },
	{ label: '@timeout', detail: '500ms | 10s | 2m', apply: '@timeout ' },
	{ label: '@expect status', detail: '200 | 2xx | 200|201', apply: '@expect status ' },
	{ label: '@expect json', detail: '<jq> <op> <value>', apply: '@expect json .' },
	{ label: '@expect json in', detail: '<jq> in [<values>]', apply: '@expect json . in [' },
	{ label: '@retry until', detail: 'until <duration> every <duration>', apply: '@retry until ' },
	{ label: '@capture', detail: 'NAME=<jq> | header X | status', apply: '@capture ' }
];

const OPERATORS: Completion[] = ['==', '!=', '>', '>=', '<', '<=', 'exists', 'matches', 'contains', 'in'].map(
	(op) => ({ label: op, type: 'keyword' })
);

/** Builds a completion source; `vars` is read lazily so it stays current. */
export function sankhCompletions(vars: () => VarOption[]) {
	return (ctx: CompletionContext): CompletionResult | null => {
		const line = ctx.state.doc.lineAt(ctx.pos);
		const before = line.text.slice(0, ctx.pos - line.from);

		const variable = /(?:^|[^\\])\$(\{?)([A-Za-z_][A-Za-z0-9_]*)?$/.exec(before);
		if (variable) {
			const braced = variable[1] === '{';
			const after = line.text.slice(ctx.pos - line.from);
			const closed = braced && /^[A-Za-z0-9_]*\}/.test(after);
			return {
				from: ctx.pos - (variable[2]?.length ?? 0),
				options: vars().map((v) => ({
					label: v.name,
					detail: v.detail,
					type: 'variable',
					boost: v.status === 'ok' ? 1 : 0,
					apply: braced && !closed ? `${v.name}}` : v.name
				})),
				validFor: /^[A-Za-z0-9_]*$/
			};
		}

		if (/^\s*#/.test(before)) {
			const ann = /@[\w ]*$/.exec(before);
			if (ann && !/@expect json .+ /.test(before)) {
				return { from: ctx.pos - ann[0].length, options: ANNOTATIONS };
			}
			if (/@expect json \S+ \w*$/.test(before)) {
				const word = /\w*$/.exec(before)![0];
				return { from: ctx.pos - word.length, options: OPERATORS };
			}
		}
		return null;
	};
}
