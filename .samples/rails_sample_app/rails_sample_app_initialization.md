# Simple example project: create a new Rails project inside your fork

The following command creates a new Rails app as an untracked subdirectory of this repo (the parent-directory pattern).

```bash
docker run --rm --volume ${HOST_WORKSPACE_DIR:-.}:/app --workdir /app -e HOST_UID=$(id -u) -e HOST_GID=$(id -g) ruby:latest bash -c 'gem install rails && rails new sample_app_1 --database=postgresql && chown -R $HOST_UID:$HOST_GID sample_app_1'
```
For best results, put a `docker-compose.yaml` in the sample app so Postgres and the app share a project network. Copy the example below when you create a new project.

Example `sample_app_1/docker-compose.yaml`:
```yaml
name: sample_app_1

services:
  sample_app_1:
    build:
      context: .
      dockerfile: Dockerfile
    environment:
      - RAILS_ENV=development
      - SECRET_KEY_BASE=secret
      - DATABASE_URL=postgres://postgres:password@postgres:5432/sample_app_1_development
    ports:
      - "3000:80"
      # available on the host machine and at super_projects default network localhost (http://localhost:3000)
      # available from the devcontainer at http://sample_app_1 once the sidecar has attached the devcontainer to this stack's network
      # Note: To be able to access sample_app_1 (from within the devcontainer), Rails needs `config.hosts << "sample_app_1"` in development.rb
    volumes:
      # Compose uses the host Docker socket, so bind sources must be host paths. Inside the devcontainer, HOST_WORKSPACE_DIR is that host workspace. On the host it is unset, so `..` is this project's parent.
      - ${HOST_WORKSPACE_DIR:-..}/sample_app_1:/rails
    depends_on:
      postgres:
        condition: service_healthy

  postgres:
    image: postgres:18.3
    environment:
      POSTGRES_USER: postgres
      POSTGRES_PASSWORD: password
      POSTGRES_DB: sample_app_1_development
    volumes:
      - sample_app_1_postgres_data:/var/lib/postgresql
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U postgres"]
      interval: 5s
      timeout: 5s
      retries: 5

volumes:
  sample_app_1_postgres_data:
    external: false
    name: sample_app_1_postgres_data
```

## Browser access from the devcontainer

With `localhost_forward_proxy: true` enabled in `.devcontainer/config/feature_config/feature_config.override.yaml` (off by default), published `ports:` are mirrored onto container `localhost` (`127.0.0.1` and `::1`). After `docker compose up`, open **http://localhost:3000** in devcontainer Chrome (or `chrome-devtools-mcp`) without any extra Compose network entry or Rails `config.hosts` change.

Details: [`.devcontainer/tools/localhost_forward_proxy/.directory_information.md`](../../.devcontainer/tools/localhost_forward_proxy/.directory_information.md).
