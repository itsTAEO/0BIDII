# 0BIDII server as a self-contained image (for Docker hosts where you'd rather build than copy a binary).
# Build from the repository root:
#   docker build -f zimaos/Dockerfile -t 0bidii-zima .
#   docker run -d --name 0bidii -p 8780:8780 -v /DATA/AppData/0bidii/data:/data 0bidii-zima
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p obidii-zima

FROM alpine:3.22
COPY --from=build /src/target/release/0bidii-zima /usr/local/bin/0bidii-zima
ENV OBIDII_DATA=/data
VOLUME /data
EXPOSE 8780 8781
HEALTHCHECK --interval=60s --timeout=5s --retries=3 CMD ["/usr/local/bin/0bidii-zima", "healthcheck"]
CMD ["/usr/local/bin/0bidii-zima"]
