import { defineConfig } from 'vitepress'

export default defineConfig({
  title: 'Moat',
  description: 'Docker containers with limits the Linux kernel actually enforces. A node daemon for people who build their own hosting panel.',
  base: '/moat/',
  cleanUrls: true,
  lastUpdated: true,
  srcExclude: ['README.md'],
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/moat/logo.svg' }],
    ['meta', { name: 'theme-color', content: '#0e7490' }],
    ['meta', { property: 'og:title', content: 'Moat' }],
    ['meta', { property: 'og:description', content: 'Docker containers with limits the Linux kernel actually enforces.' }],
  ],
  themeConfig: {
    logo: '/logo.svg',
    nav: [
      { text: 'Guide', link: '/guide/introduction', activeMatch: '/guide/' },
      { text: 'Build a panel', link: '/panel/overview', activeMatch: '/panel/' },
      { text: 'CLI', link: '/reference/cli' },
      { text: 'API reference', link: '/api/', target: '_self' },
      {
        text: 'v0.1.0',
        items: [
          { text: 'Changelog', link: 'https://github.com/33dew/moat/blob/main/CHANGELOG.md' },
          { text: 'Releases', link: 'https://github.com/33dew/moat/releases' },
        ],
      },
    ],
    sidebar: {
      '/guide/': [
        {
          text: 'Getting started',
          items: [
            { text: 'Introduction', link: '/guide/introduction' },
            { text: 'Install', link: '/guide/install' },
            { text: 'Quick start', link: '/guide/quick-start' },
            { text: 'Configuration', link: '/guide/configuration' },
          ],
        },
        {
          text: 'Running servers',
          items: [
            { text: 'Limits', link: '/guide/limits' },
            { text: 'Servers and install scripts', link: '/guide/servers' },
            { text: 'Ports, websites and TLS', link: '/guide/networking' },
            { text: 'Files and SFTP', link: '/guide/files' },
            { text: 'Backups', link: '/guide/backups' },
            { text: 'Metrics', link: '/guide/metrics' },
          ],
        },
        {
          text: 'Operating a node',
          items: [
            { text: 'Security', link: '/guide/security' },
            { text: 'Upgrading', link: '/guide/upgrading' },
          ],
        },
      ],
      '/panel/': [
        {
          text: 'Build a panel',
          items: [
            { text: 'Overview', link: '/panel/overview' },
            { text: 'Tokens and scopes', link: '/panel/tokens' },
            { text: 'Live console', link: '/panel/console' },
            { text: 'Webhooks', link: '/panel/webhooks' },
            { text: 'SFTP logins', link: '/panel/sftp' },
            { text: 'TypeScript SDK', link: '/panel/sdk' },
            { text: 'Examples', link: '/panel/examples' },
          ],
        },
      ],
    },
    socialLinks: [{ icon: 'github', link: 'https://github.com/33dew/moat' }],
    editLink: {
      pattern: 'https://github.com/33dew/moat/edit/main/docs/:path',
      text: 'Edit this page on GitHub',
    },
    search: { provider: 'local' },
    footer: {
      message: 'Released under the MIT License.',
      copyright: 'Copyright © Michał Romanowski',
    },
  },
})
