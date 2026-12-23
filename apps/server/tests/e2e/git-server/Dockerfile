FROM public.ecr.aws/docker/library/busybox:1.37@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028 AS base
FROM alpine:3@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
RUN apk add --no-cache git git-daemon lighttpd openssl \
    && git config --system uploadpack.allowAnySHA1InWant true \
    && git config --system safe.directory '*' \
    && git config --system user.name fixture \
    && git config --system user.email fixture@example.test \
    && mkdir -p /srv/www/cgi-bin /srv/git /srv/tokens
COPY --from=base / /srv/base
RUN tar -cf /srv/base.tar -C /srv/base .
COPY publish /usr/local/bin/
COPY lighttpd.conf /etc/lighttpd/
COPY git /srv/www/cgi-bin/
RUN chmod +x /srv/www/cgi-bin/* /usr/local/bin/publish
CMD ["lighttpd", "-D", "-f", "/etc/lighttpd/lighttpd.conf"]
