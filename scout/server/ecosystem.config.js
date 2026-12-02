// pm2 start ecosystem.config.js && pm2 save
module.exports = {
    apps: [{
        name: 'sparta-scout',
        script: 'server.js',
        cwd: __dirname,
        instances: 1,          // one process: uploads are written to local disk
        autorestart: true,
        max_memory_restart: '200M',
    }],
};
