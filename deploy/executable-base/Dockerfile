FROM scratch
COPY --chmod=0555 guard /infuser-guard
COPY --chmod=0444 ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
WORKDIR /app
USER 1000:1000
LABEL org.infuser.base.executable="1" org.infuser.base.session-pipes="1"
HEALTHCHECK --interval=1s --timeout=3s --retries=3 CMD ["/infuser-guard","probe"]
ENTRYPOINT ["/infuser-guard"]
