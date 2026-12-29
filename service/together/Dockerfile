FROM node:24-alpine
WORKDIR /app
COPY package*.json ./
RUN npm ci --omit=dev
COPY server.mjs companion.mjs remote.html ./
RUN mkdir /app/groups && chown node:node /app/groups
USER node
EXPOSE 8090
CMD ["node", "server.mjs"]
