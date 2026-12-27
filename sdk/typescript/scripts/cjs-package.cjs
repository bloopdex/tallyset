// dist/cjs holds the CommonJS build; this marks it so Node does not read it as ESM ("type": "module" above).
require("node:fs").writeFileSync(`${__dirname}/../dist/cjs/package.json`, '{ "type": "commonjs" }\n');
