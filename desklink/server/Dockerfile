# Zaki Link relay server — for Coolify (Build Pack: Dockerfile, Base Directory: /desklink/server, Port: 8080)
FROM node:22-alpine

ENV NODE_ENV=production \
    PORT=8080 \
    HOST=0.0.0.0 \
    DATA_DIR=/data \
    # the relay only forwards bytes; a small heap is plenty and keeps RAM low
    NODE_OPTIONS=--max-old-space-size=128

# Coolify passes the commit it builds from; /health shows its first 12 characters (empty when it does not)
ARG SOURCE_COMMIT=
ENV SOURCE_COMMIT=$SOURCE_COMMIT

WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --omit=dev && npm cache clean --force
COPY server.js updates.js ./
COPY mobile ./mobile
COPY get ./get

# /data holds keys.json (which id belongs to which client) and aliases.json (the user names; back it up with keys.json). Mount a Coolify
# persistent volume here; without it ids can be re-claimed after a redeploy.
RUN mkdir -p /data && chown -R node:node /data /app
USER node

EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD node -e "fetch('http://127.0.0.1:'+(process.env.PORT||8080)+'/health').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"

CMD ["node", "server.js"]
