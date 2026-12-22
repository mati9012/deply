FROM alpine:3@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
RUN apk add --no-cache busybox-extras git git-daemon \
    && git config --system uploadpack.allowAnySHA1InWant true \
    && git config --system safe.directory '*' \
    && git config --system user.name fixture \
    && git config --system user.email fixture@example.test \
    && mkdir -p /srv/www/cgi-bin /srv/git
COPY git publish /usr/local/bin/
RUN mv /usr/local/bin/git /srv/www/cgi-bin/git \
    && chmod +x /srv/www/cgi-bin/git /usr/local/bin/publish
CMD ["busybox-extras", "httpd", "-f", "-p", "8000", "-h", "/srv/www"]
