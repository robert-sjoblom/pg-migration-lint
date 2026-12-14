# Stage 1: Build the fat JAR using Maven
#
# The release build runs in this stage's image too: prepare-release.yml reads
# it from this line (scripts/release/bridge-build-image.sh), which is why it
# is pinned by digest and why this file has no continued lines and no
# here-documents. The tag is moved by hand, with the bridge-build stage of
# Dockerfile.test: see "Moving the Maven image" in RELEASING.md.
FROM maven:3.9.16-eclipse-temurin-21@sha256:99e61abcff91a9b1333463bd8451fb18495d6eba9250ac66a338b518f8278320 AS build

WORKDIR /build

# Copy the POM first to cache dependency downloads
COPY pom.xml .
RUN mvn org.apache.maven.plugins:maven-dependency-plugin:go-offline -q

# Copy source and build the shaded JAR
COPY src/ src/
RUN mvn package -q -DskipTests

# Stage 2: Slim runtime image with just JRE and the JAR
FROM eclipse-temurin:21-jre-alpine@sha256:5d7689f47d670aca766b9503a70bccc2d73b4eb9221ae8f714ae958313c4ce70

WORKDIR /app

# Copy the shaded (fat) JAR from the build stage
COPY --from=build /build/target/liquibase-bridge-1.0.0.jar /app/liquibase-bridge.jar

ENTRYPOINT ["java", "-jar", "/app/liquibase-bridge.jar"]
