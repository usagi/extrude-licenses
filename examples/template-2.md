| Package | Version | License | Authors |
| --- | --- | --- | --- |
{{#each}}
| {{#if repository}}[{name|md}]({repository}){{/if}}{{#unless repository}}{name|md}{{/unless}} | {version|md} | {license|md} | {authors|md} |
{{/each}}
